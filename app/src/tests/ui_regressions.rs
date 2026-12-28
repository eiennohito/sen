use super::*;
use slint::platform::WindowEvent;

#[test]
fn keyboard_rings_follow_input_and_cover_friend_rows() {
    std::thread::spawn(|| {
        let window = snapshot::install().unwrap();
        let ui = create_app_window().unwrap();
        ui.global::<NewChatState>()
            .set_new_chat_friends(ModelRc::new(VecModel::from(vec![ComposeFriend {
                id: "friend".into(),
                name: "Friend".into(),
                ..Default::default()
            }])));
        let weak = ui.as_weak();
        ui.global::<NewChatState>().on_open_new_chat(move || {
            weak.unwrap()
                .global::<NewChatState>()
                .set_new_chat_open(true);
        });
        let toggled = Rc::new(std::cell::Cell::new(0));
        let count = toggled.clone();
        ui.global::<NewChatState>().on_new_chat_toggle(move |id| {
            assert_eq!(id, "friend");
            count.set(count.get() + 1);
        });
        ui.global::<NewChatState>().set_new_chat_open(true);
        ui.show().unwrap();
        snapshot::render(&window, (980, 720)).unwrap();
        use slint::platform::Key;
        let pointer = || click_at(&ui, slint::LogicalPosition::new(1., 1.));
        let modifiers = [
            Key::Shift,
            Key::ShiftR,
            Key::Control,
            Key::ControlR,
            Key::Alt,
            Key::AltGr,
            Key::Meta,
            Key::MetaR,
            Key::CapsLock,
        ];
        let events = modifiers.into_iter().map(|key| (key, None, false)).chain([
            (Key::Control, Some("c".into()), false),
            (Key::ControlR, Some("c".into()), false),
            (Key::Meta, Some("c".into()), false),
            (Key::MetaR, Some("c".into()), false),
            (Key::Alt, Some(Key::LeftArrow.into()), true),
        ]);
        for (modifier, key, expected) in events {
            pointer();
            if let Some(key) = key {
                chord(&ui, modifier, key);
            } else {
                press(&ui, modifier);
            }
            assert_eq!(
                ui.global::<ShellState>().get_keyboard_navigation(),
                expected,
                "navigation mode after {modifier:?}"
            );
        }
        press(&ui, Key::Tab);
        pointer();
        assert!(!ui.global::<ShellState>().get_keyboard_navigation());
        for keyboard in [false, true] {
            press(&ui, Key::Escape);
            let opener = element(&ui, "New chat");
            if keyboard {
                ui.invoke_focus_search();
                chord(&ui, Key::Shift, Key::Tab.into());
                assert_eq!(focus_label(&ui), "New chat");
                press(&ui, Key::Return);
            } else {
                let p = opener.absolute_position();
                click_at(&ui, slint::LogicalPosition::new(p.x + 8., p.y + 8.));
            }
            assert!(ui.global::<NewChatState>().get_new_chat_open());
            assert_eq!(
                ui.global::<ShellState>().get_keyboard_navigation(),
                keyboard
            );
            if keyboard {
                press(&ui, Key::Escape);
            } else {
                let close = element(&ui, "Close new chat");
                let p = close.absolute_position();
                click_at(&ui, slint::LogicalPosition::new(p.x + 8., p.y + 8.));
            }
            assert!(!ui.global::<NewChatState>().get_new_chat_open());
            assert_eq!(
                ui.global::<ShellState>().get_keyboard_navigation(),
                keyboard
            );
        }
        ui.global::<NewChatState>().set_new_chat_query("".into());
        ui.global::<NewChatState>().set_new_chat_open(true);
        snapshot::render(&window, (980, 720)).unwrap();
        let row = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, "Friend")
            .find(|e| {
                e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Checkbox)
            })
            .unwrap();
        let list_row =
            i_slint_backend_testing::ElementHandle::find_by_element_type_name(&ui, "ListRow")
                .next()
                .unwrap();
        assert!(
            row.size().width >= list_row.size().width,
            "checkbox is narrower than its row"
        );
        let p = row.absolute_position();
        let size = row.size();
        let edges = |pixels: slint::SharedPixelBuffer<slint::Rgb8Pixel>| {
            [p.x, p.x + size.width - 1.].map(|x| {
                let pixel = pixels.as_slice()[(p.y + size.height / 2.) as usize * 980 + x as usize];
                (pixel.r, pixel.g, pixel.b)
            })
        };
        let unfocused = edges(snapshot::render(&window, (980, 720)).unwrap());
        click_at(
            &ui,
            slint::LogicalPosition::new(p.x + size.width / 2., p.y + size.height / 2.),
        );
        assert_eq!(
            edges(snapshot::render(&window, (980, 720)).unwrap()),
            unfocused
        );
        let search = element(&ui, "Find friends for new chat");
        let search_position = search.absolute_position();
        click_at(
            &ui,
            slint::LogicalPosition::new(search_position.x + 8., search_position.y + 8.),
        );
        press(&ui, slint::platform::Key::Tab);
        assert_eq!(focus_label(&ui), "Friend");
        let focused = edges(snapshot::render(&window, (980, 720)).unwrap());
        assert!(
            focused
                .iter()
                .zip(unfocused)
                .all(|(after, before)| *after != before)
        );
        assert_eq!(focused[0], focused[1], "ring must surround both row edges");
        use i_slint_core::{
            item_tree::ParentItemTraversalMode,
            items::{BasicBorderRectangle, Clip},
        };
        let mut rings = Vec::new();
        focus_item(&ui).visit_descendants(|item| {
            if let Some(rect) = item.downcast::<BasicBorderRectangle>()
                && rect.as_pin_ref().border_width().get() > 0.
            {
                rings.push(item.clone());
            }
            std::ops::ControlFlow::<()>::Continue(())
        });
        let ring = rings.first().expect("focused row has no ring");
        let p = ring.map_to_window(Default::default());
        let size = ring.geometry().size;
        let mut ancestor = ring.parent_item(ParentItemTraversalMode::StopAtPopups);
        let mut clipped = false;
        while let Some(item) = ancestor {
            if let Some(clip) = item.downcast::<Clip>()
                && clip.as_pin_ref().clip()
            {
                clipped = true;
                let origin = item.map_to_window(Default::default());
                let bounds = item.geometry().size;
                assert!(
                    p.x >= origin.x
                        && p.y >= origin.y
                        && p.x + size.width <= origin.x + bounds.width
                        && p.y + size.height <= origin.y + bounds.height,
                    "row ring escapes Pane clip"
                );
            }
            ancestor = item.parent_item(ParentItemTraversalMode::StopAtPopups);
        }
        assert!(clipped, "row ring has no Pane clip");
        toggled.set(0);
        for (key, expected) in [(slint::SharedString::from(" "), 1), (Key::Return.into(), 2)] {
            press(&ui, key);
            assert_eq!(toggled.get(), expected);
        }
        press(&ui, Key::Tab);
        assert_eq!(focus_label(&ui), "Cancel");
    })
    .join()
    .unwrap();
}

#[test]
fn new_contact_header_uses_friends_cached_avatar_before_send() {
    std::thread::spawn(|| {
        let _platform = snapshot::install().unwrap();
        let (ui, _runtime, _worker) =
            test_window(sen::backend::FakeBackend::canned(), |_, _, _| {});
        let mut presenter = presenter::Presenter::default();
        presenter.install(&ui);
        let asset = sen::client::desktop::assets::Asset::avatar("/friend").unwrap();
        let friend = Friend {
            id: "friend".into(),
            name: Some("Friend".into()),
            avatar: Some(asset.clone()),
            ..Default::default()
        };
        let mut state = AppState::default();
        state.friends.push(friend.clone());
        state.contacts.insert(friend.id.clone(), friend);
        state.select(ChatId("friend".into()));
        presenter.present(&ui, &state, ChatCategory::All);
        let image = green_image();
        let path = crate::tests::image_file(&image);
        let image = slint::Image::load_from_path(&path).unwrap();
        presenter.images.insert(asset.key(), path);
        presenter.patch_asset(&ui, &state, &asset.key());
        assert!(state.chats.is_empty());
        assert_eq!(ui.global::<ConversationState>().get_chat_title(), "Friend");
        let friends = ui.global::<FriendsState>().get_friends();
        let friend_row = friends.iter().find(|r| r.id == "friend").unwrap();
        assert_eq!(friend_row.avatar, image);
        assert_eq!(
            ui.global::<ConversationState>().get_chat_avatar(),
            friend_row.avatar
        );

        // The conversation arrives after the friend's picture is already cached.
        let id = ChatId("friend".into());
        state.chat_order.push(id.clone());
        state.chats.insert(
            id.clone(),
            chat_item(ChatInput {
                id,
                avatar: Some(sen::client::desktop::assets::Asset::avatar("/chat").unwrap()),
                ..Default::default()
            }),
        );
        presenter.present(&ui, &state, ChatCategory::All);
        let chat = ui.global::<ChatsState>().get_chats().row_data(0).unwrap();
        assert_eq!(chat.avatar, image);
        assert_eq!(
            ui.global::<ConversationState>().get_chat_avatar(),
            chat.avatar
        );
    })
    .join()
    .unwrap();
}

// #53: this must also run in the product build, without `demo`.
#[test]
fn detail_focus_restores_the_opener_without_demo() {
    std::thread::spawn(|| {
        let window = snapshot::install().unwrap();
        let ui = window::create_app_window().unwrap();
        ui.show().unwrap();
        snapshot::render(&window, (980, 720)).unwrap();
        for already_open in [false, true] {
            search(&ui).set_accessible_value("");
            if already_open {
                ui.global::<ShellState>().set_panel(PanelState::Detail);
                ui.global::<DetailState>().set_detail_depth(1);
                snapshot::render(&window, (980, 720)).unwrap();
            }
            ui.invoke_focus_search();
            focus::remember_detail(&ui, true);
            ui.global::<ShellState>().set_panel(PanelState::Detail);
            ui.global::<DetailState>().set_detail_depth(1);
            if !already_open {
                snapshot::render(&window, (980, 720)).unwrap();
            }
            ui.invoke_focus_profile_close();
            press(&ui, "x");
            assert_eq!(search(&ui).accessible_value().unwrap(), "");
            ui.global::<ShellState>().set_panel(PanelState::None);
            ui.global::<DetailState>().set_detail_depth(0);
            snapshot::render(&window, (980, 720)).unwrap();
            focus::restore_detail(&ui, true);
            press(&ui, "x");
            assert_eq!(
                search(&ui).accessible_value().unwrap(),
                "x",
                "closing detail must restore its opener"
            );
        }
        ui.global::<ShellState>().set_account_mid("self".into());
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ComposerState>()
            .set_composer_mode(ComposerMode::Idle);
        for width in [1280, 420] {
            snapshot::render(&window, (width, 720)).unwrap();
            let mut openers = vec![
                FocusOpener::None,
                FocusOpener::MemberList,
                FocusOpener::GroupMembers,
                FocusOpener::ProfilePhoto,
            ];
            if width == 420 {
                openers.extend([
                    FocusOpener::Search,
                    FocusOpener::Chats,
                    FocusOpener::FriendSearch,
                    FocusOpener::Friends,
                    FocusOpener::Navigation,
                ]);
            }
            for opener in openers {
                ui.invoke_restore_opener(opener);
                assert_eq!(
                    focus_label(&ui),
                    "Message draft",
                    "hidden opener {opener:?} accepted focus at {width}"
                );
                use slint::private_unstable_api::re_exports::WindowInner;
                assert!(
                    WindowInner::from_pub(ui.window())
                        .focus_item
                        .borrow()
                        .upgrade()
                        .unwrap()
                        .is_visible(),
                    "restored focus is hidden"
                );
            }
        }
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn gap_before_unread_message_keeps_its_geometry() {
    std::thread::spawn(|| {
        let window = snapshot::install().unwrap();
        let ui = window::create_app_window().unwrap();
        let mut presenter = presenter::Presenter::default();
        presenter.install(&ui);
        let mut state = AppState::default();
        state.profile.mid = "self".into();
        state.connection = Connection::Online;
        state.select(ChatId("chat".into()));
        let message = message("First unread message");
        state.gaps.push(Gap {
            before: None,
            after: message.key,
        });
        state.messages.insert(message.key, message);
        let geometry = Rc::new(RefCell::new(None));
        let reported = geometry.clone();
        ui.global::<ConversationState>()
            .on_row_geometry(move |kind, _, top, height| {
                if kind == HistoryRowKind::Gap {
                    *reported.borrow_mut() = Some((top, height));
                }
            });
        presenter.present(&ui, &state, ChatCategory::All);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ConversationState>().set_history_virtual(true);
        ui.show().unwrap();
        snapshot::render(&window, (980, 720)).unwrap();
        let without_divider = geometry.borrow().expect("gap geometry was not reported");
        ui.global::<ConversationState>()
            .set_unread_divider("1".into());
        snapshot::render(&window, (980, 720)).unwrap();
        assert_eq!(
            geometry.borrow().unwrap(),
            without_divider,
            "unread divider must not shift or shrink the preceding gap"
        );
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn remove_local_history_requires_confirmation_for_the_selected_chat() {
    std::thread::spawn(|| {
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        let conversation = ui.global::<ConversationState>();
        conversation.set_has_chat(true);
        conversation.set_chat_id("alice".into());
        conversation.set_chat_title("Alice".into());
        ui.global::<ShellState>().set_show_conversation(true);
        let removed = Rc::new(RefCell::new(Vec::new()));
        let captured = removed.clone();
        conversation.on_clear_history(move |chat, period| {
            captured.borrow_mut().push((chat.to_string(), period));
        });
        ui.show().unwrap();
        slint::platform::update_timers_and_animations();
        let click = |label| {
            element(&ui, label).mock_single_click(slint::platform::PointerEventButton::Left);
            slint::platform::update_timers_and_animations();
        };
        for (label, period) in [
            ("Messages older than 2 years…", HistoryPeriod::TwoYears),
            ("Messages older than 1 year…", HistoryPeriod::OneYear),
            ("Messages older than 6 months…", HistoryPeriod::SixMonths),
            ("Messages older than 3 months…", HistoryPeriod::ThreeMonths),
            ("Messages older than 1 week…", HistoryPeriod::OneWeek),
        ] {
            click("More");
            click("Clear chat history");
            click(label);
            assert!(ui.global::<ShellState>().get_modal_open());
            assert_eq!(conversation.get_clear_period(), period);
            click("Cancel");
            assert!(removed.borrow().is_empty());
        }
        click("More");
        click("Clear chat history");
        click("All messages…");
        click("Delete messages");
        assert_eq!(
            *removed.borrow(),
            vec![("alice".to_string(), HistoryPeriod::All)]
        );
        assert!(!ui.global::<ShellState>().get_modal_open());
        ui.hide().unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn copy_message_preserves_the_selected_text() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        i_slint_backend_testing::init_no_event_loop();
        let (ui, _runtime, _worker) =
            test_window(sen::backend::FakeBackend::canned(), |_, _, _| {});
        let mut presenter = presenter::Presenter::default();
        presenter.install(&ui);
        let mut state = AppState::default();
        state.select(ChatId("chat".into()));
        let message = message("keep this selection");
        state.messages.insert(message.key, message);
        presenter.present(&ui, &state, ChatCategory::All);
        ui.global::<ShellState>().set_show_conversation(true);
        let copied = Rc::new(RefCell::new(String::new()));
        let capture = copied.clone();
        ui.global::<ContentState>()
            .on_copy_text(move |text| *capture.borrow_mut() = text.to_string());
        ui.show().unwrap();
        slint::platform::update_timers_and_animations();
        let body = ElementHandle::find_by_element_id(&ui, "Message::body")
            .next()
            .unwrap();
        body.mock_single_click(slint::platform::PointerEventButton::Left);
        body.set_accessible_selection_offsets(5, 9);
        body.mock_single_click(slint::platform::PointerEventButton::Right);
        slint::platform::update_timers_and_animations();
        ElementHandle::find_by_accessible_label(&ui, "Copy message")
            .next()
            .expect("message menu did not open")
            .mock_single_click(slint::platform::PointerEventButton::Left);
        slint::platform::update_timers_and_animations();
        assert_eq!(*copied.borrow(), "keep this selection");
        let ctrl = |text: &str| {
            use slint::platform::WindowEvent;
            let keys = [
                slint::platform::Key::Control.into(),
                slint::SharedString::from(text),
            ];
            for text in &keys {
                ui.window()
                    .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            }
            for text in keys.into_iter().rev() {
                ui.window()
                    .dispatch_event(WindowEvent::KeyReleased { text });
            }
        };
        ctrl("c");
        ui.invoke_focus_composer();
        ui.global::<AttachmentState>().on_paste_attachment(|| false);
        ctrl("v");
        assert_eq!(
            ui.global::<ComposerState>().get_draft(),
            "this",
            "Copy message changed the selection"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn members_search_keeps_alt_arrows_for_editing() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(1280., 900.));
        ui.global::<ShellState>().set_panel(PanelState::Detail);
        ui.global::<DetailState>().set_detail_depth(1);
        ui.global::<DetailState>()
            .set_detail_page(DetailPageMode::Members);
        slint::platform::update_timers_and_animations();
        let switches = Rc::new(std::cell::Cell::new(0));
        let recorded = switches.clone();
        ui.global::<ChatsState>()
            .on_switch_chat(move |_| recorded.set(recorded.get() + 1));
        ElementHandle::find_by_accessible_label(&ui, "Search members")
            .next()
            .unwrap()
            .mock_single_click(slint::platform::PointerEventButton::Left);
        for text in [Key::Alt.into(), Key::UpArrow.into()] {
            ui.window().dispatch_event(WindowEvent::KeyPressed { text });
        }
        for text in [Key::UpArrow.into(), Key::Alt.into()] {
            ui.window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
        assert_eq!(switches.get(), 0, "Alt+Up in members search switched chat");
        assert_eq!(focus_label(&ui), "Search members");
    })
    .join()
    .unwrap();
}

#[test]
fn notice_banner_f6_leaves_for_history() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.global::<ShellState>().set_account_mid("self".into());
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ShellState>()
            .set_connection(ConnectionState::SignedOut);
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        slint::platform::update_timers_and_animations();
        ElementHandle::find_by_accessible_label(&ui, "Connection needs attention")
            .next()
            .unwrap()
            .mock_single_click(slint::platform::PointerEventButton::Left);
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::F6.into(),
        });
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::F6.into(),
        });
        assert_eq!(focus_label(&ui), "Message history");
    })
    .join()
    .unwrap();
}

#[test]
fn viewer_returns_to_current_photo_key_or_history_after_recycling() {
    std::thread::spawn(|| {
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        let photo = |key: &str| MessageRow {
            kind: MessageKind::Photo,
            id: key.into(),
            image_key: key.into(),
            has_picture: true,
            picture: green_image(),
            ..Default::default()
        };
        let rows = Rc::new(slint::VecModel::from(vec![photo("first"), photo("second")]));
        ui.global::<ConversationState>()
            .set_messages(rows.clone().into());
        let opened = Rc::new(RefCell::new(String::new()));
        let recorded = opened.clone();
        ui.global::<ViewerState>()
            .on_open_photo(move |key| *recorded.borrow_mut() = key.to_string());
        let weak = ui.as_weak();
        ui.global::<ShellState>().on_request_panel(move |panel| {
            let ui = weak.upgrade().unwrap();
            ui.global::<ShellState>().set_panel(panel);
            if panel == PanelState::None {
                ui.invoke_focus_history();
            }
        });
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        slint::platform::update_timers_and_animations();
        for recycled in [false, true] {
            ui.invoke_focus_history();
            ui.invoke_show_viewer("first".into());
            slint::platform::update_timers_and_animations();
            ui.global::<ViewerState>().set_viewer_key("second".into());
            if recycled {
                rows.set_row_data(1, photo("replacement"));
            }
            ui.global::<ViewerState>().invoke_close_viewer();
            slint::platform::update_timers_and_animations();
            if recycled {
                assert_eq!(
                    focus_label(&ui),
                    "Message history",
                    "recycled photo received focus for another message"
                );
            } else {
                ui.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Return.into(),
                });
                ui.window().dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Return.into(),
                });
                assert_eq!(
                    *opened.borrow(),
                    "second",
                    "closing after Next focused the original photo"
                );
            }
        }
    })
    .join()
    .unwrap();
}

#[test]
fn virtual_wheel_frames_update_latest_and_top_paging() {
    std::thread::spawn(|| {
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ConversationState>().set_history_virtual(true);
        ui.global::<ConversationState>().set_messages(
            Rc::new(slint::VecModel::from(
                (0..100)
                    .map(|i| MessageRow {
                        id: i.to_string().into(),
                        body: format!("Wheel message {i}").into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        let pages = Rc::new(std::cell::Cell::new(0));
        let recorded = pages.clone();
        let weak = ui.as_weak();
        ui.global::<ConversationState>()
            .on_history_scrolled(move || {
                if weak
                    .upgrade()
                    .unwrap()
                    .global::<ConversationState>()
                    .get_history_y()
                    >= -30.
                {
                    recorded.set(recorded.get() + 1);
                }
            });
        let frame = || {
            advance(20);
            slint::platform::update_timers_and_animations();
        };
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        for _ in 0..10 {
            frame();
        }
        ui.invoke_history_jump(-100000.);
        for _ in 0..10 {
            frame();
        }
        let bottom = ui.global::<ConversationState>().get_history_y();
        assert!(bottom < -1000.);
        // Wheel frames update content-y after Flickable's single, pre-motion flicked callback.
        ui.global::<ConversationState>()
            .set_history_y(bottom + 120.);
        frame();
        assert!(
            !ui.global::<ConversationState>().get_following(),
            "a wheel frame away from bottom must show Latest"
        );
        ui.global::<ConversationState>().set_new_count(3);
        ui.global::<ConversationState>().set_history_y(bottom);
        frame();
        assert!(
            ui.global::<ConversationState>().get_following(),
            "the final wheel frame must resume following"
        );
        assert_eq!(ui.global::<ConversationState>().get_new_count(), 0);
        ui.global::<ConversationState>().set_history_y(0.);
        frame();
        assert!(
            pages.get() > 0,
            "the top wheel frame must request older history"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn busy_controls_refuse_focus_and_activation() {
    std::thread::spawn(|| {
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(360., 720.));
        ui.global::<ShellState>().set_panel(PanelState::SignIn);
        ui.global::<ShellState>()
            .set_connection(ConnectionState::SigningIn);
        ui.global::<AuthState>()
            .set_auth_phase(AuthPhase::Cancelling);
        ui.invoke_focus_search();
        ui.invoke_focus_auth_start();
        assert_ne!(focus_label(&ui), "Cancelling…");
        ui.global::<ShellState>().set_panel(PanelState::None);
        ui.global::<ShellState>().set_account_mid("self".into());
        ui.invoke_focus_search();
        ui.invoke_focus_connection_first();
        assert!(!ui.global::<ShellState>().get_sign_in_available());
        assert!(!visible(&ui, "Sign in again"));
        assert_ne!(focus_label(&ui), "Sign in again");
        ui.global::<ShellState>()
            .set_connection(ConnectionState::Online);
        ui.global::<ComposerState>()
            .set_composer_mode(ComposerMode::Unavailable);
        ui.invoke_focus_search();
        let opener = focus_label(&ui);
        ui.invoke_focus_composer();
        assert_eq!(
            focus_label(&ui),
            opener,
            "unavailable composer pulled focus to the rail"
        );
        ui.global::<ShellState>().set_panel(PanelState::Detail);
        ui.global::<DetailState>().set_detail_depth(1);
        ui.global::<DetailState>()
            .set_detail_page(DetailPageMode::Group);
        ui.global::<DetailState>().set_detail_busy(true);
        slint::platform::update_timers_and_animations();
        ui.invoke_focus_profile_close();
        press(&ui, Key::Tab);
        assert_eq!(focus_label(&ui), "Open profile photo");
        press(&ui, Key::Tab);
        assert_eq!(focus_label(&ui), "Members (0)");
        press(&ui, Key::Tab);
        assert_eq!(focus_label(&ui), "Close details");
        let leave = element(&ui, "Leave group");
        assert_eq!(leave.accessible_enabled(), Some(false));
        leave.invoke_accessible_default_action();
        leave.mock_single_click(slint::platform::PointerEventButton::Left);
        assert_eq!(
            ui.global::<DetailState>().get_detail_dialog(),
            DetailAction::None
        );
        ui.global::<ShellState>().set_panel(PanelState::None);
        ui.global::<NewChatState>().set_new_chat_open(true);
        slint::platform::update_timers_and_animations();
        assert_eq!(focus_label(&ui), "Find friends for new chat");
        ui.global::<NewChatState>().set_new_chat_busy(true);
        chord(&ui, Key::Shift, Key::Tab.into());
        assert_ne!(focus_label(&ui), "Close new chat");
        let close = element(&ui, "Close new chat");
        assert_eq!(close.accessible_enabled(), Some(false));
        close.invoke_accessible_default_action();
        assert!(ui.global::<NewChatState>().get_new_chat_open());
        let p = close.absolute_position();
        let size = close.size();
        click_at(
            &ui,
            slint::LogicalPosition::new(p.x + size.width / 2., p.y + size.height / 2.),
        );
        assert!(ui.global::<NewChatState>().get_new_chat_open());
    })
    .join()
    .unwrap();
}

#[test]
fn busy_profile_action_ignores_click_enter_and_tab() {
    std::thread::spawn(|| {
        i_slint_backend_testing::init_no_event_loop();
        let (ui, _runtime, _worker) =
            test_window(sen::backend::FakeBackend::canned(), |_, _, _| {});
        ui.window().set_size(slint::LogicalSize::new(360., 720.));
        ui.global::<ShellState>().set_panel(PanelState::Detail);
        ui.global::<DetailState>().set_detail_depth(1);
        ui.global::<DetailState>().set_profile_friend(true);
        ui.global::<DetailState>().set_profile_available(true);
        ui.show().unwrap();
        slint::platform::update_timers_and_animations();
        ui.invoke_focus_profile_close();
        for expected in ["Close details", "Open profile photo", "Chat", "Rename"] {
            press(&ui, slint::platform::Key::Tab);
            assert_eq!(focus_label(&ui), expected);
        }
        ui.global::<DetailState>().set_detail_busy(true);
        press(&ui, slint::platform::Key::Return);
        let rename = element(&ui, "Rename");
        assert_eq!(rename.accessible_enabled(), Some(false));
        rename.mock_single_click(slint::platform::PointerEventButton::Left);
        assert_eq!(
            ui.global::<DetailState>().get_detail_dialog(),
            DetailAction::None
        );
        ui.invoke_focus_profile_close();
        for expected in [
            "Close details",
            "Open profile photo",
            "Chat",
            "Profile more",
        ] {
            press(&ui, slint::platform::Key::Tab);
            assert_eq!(focus_label(&ui), expected);
        }
        ui.global::<DetailState>().set_detail_busy(false);
        rename.mock_single_click(slint::platform::PointerEventButton::Left);
        assert_eq!(focus_label(&ui), "Name");
        assert_eq!(
            ui.global::<DetailState>().get_detail_dialog(),
            DetailAction::Rename
        );
    })
    .join()
    .unwrap();
}

#[test]
fn checkbox_uses_space_but_not_return() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let ui = window::create_app_window().unwrap();
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        ui.global::<ShellState>().set_panel(PanelState::Settings);
        let checkbox = ElementHandle::find_by_accessible_label(&ui, "Enter sends")
            .next()
            .unwrap();
        checkbox.mock_single_click(slint::platform::PointerEventButton::Left);
        let checked = checkbox.accessible_checked().unwrap();
        for (key, expected) in [
            (slint::SharedString::from(" "), !checked),
            (Key::Return.into(), !checked),
            (slint::SharedString::from(" "), checked),
        ] {
            press(&ui, key);
            assert_eq!(checkbox.accessible_checked(), Some(expected));
        }
    })
    .join()
    .unwrap();
}

#[test]
fn dialog_scrim_blocks_wheel_scrolling() {
    std::thread::spawn(|| {
        use slint::platform::WindowEvent;
        let platform = snapshot::install().unwrap();
        let ui = window::create_app_window().unwrap();
        ui.global::<ShellState>().set_account_mid("self".into());
        let chats = (0..30)
            .map(|i| ChatRow {
                title: format!("Chat {i}").into(),
                accessible_label: format!("Chat {i}, ").into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.global::<ChatsState>()
            .set_chats(ModelRc::from(Rc::new(VecModel::from(chats))));
        ui.show().unwrap();
        snapshot::render(&platform, (1280, 900)).unwrap();
        let scroll = || {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(200., 400.),
                delta_x: 0.,
                delta_y: -120.,
            })
        };
        let position = || {
            element(&ui, "Conversations")
                .query_descendants()
                .match_predicate(|item| {
                    item.accessible_label()
                        .is_some_and(|label| label.starts_with("Chat 5, "))
                })
                .find_first()
                .expect("Conversations has no visible fixture row")
                .absolute_position()
                .y
        };
        let initial = position();
        scroll();
        assert!(
            position() < initial,
            "wheel fixture did not scroll the underlying list"
        );
        ui.global::<ShellState>().set_panel(PanelState::Settings);
        snapshot::render(&platform, (1280, 900)).unwrap();
        let before = position();
        scroll();
        assert_eq!(
            position(),
            before,
            "wheel leaked through the settings scrim"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn keyboard_navigation_updates_only_the_current_window() {
    std::thread::spawn(|| {
        i_slint_backend_testing::init_no_event_loop();
        let first = window::create_app_window().unwrap();
        use i_slint_core::context::set_window_event_hook;
        let hook = set_window_event_hook(None).unwrap().unwrap();
        let installed = std::ptr::from_ref(&*hook);
        set_window_event_hook(Some(hook)).unwrap();
        let second = window::create_app_window().unwrap();
        let hook = set_window_event_hook(None).unwrap().unwrap();
        assert!(
            std::ptr::eq(installed, &*hook),
            "recreating a window installed another input hook"
        );
        set_window_event_hook(Some(hook)).unwrap();
        first.global::<ShellState>().set_keyboard_navigation(false);
        second.global::<ShellState>().set_keyboard_navigation(false);
        second
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: "x".into() });
        assert!(second.global::<ShellState>().get_keyboard_navigation());
        assert!(
            !first.global::<ShellState>().get_keyboard_navigation(),
            "an old window still receives input hooks"
        );
    })
    .join()
    .unwrap();
}

slint::slint! {
    #[edition = "1.19"]
    import { Button } from "../../ui/button.slint";
    import { IconButton } from "../../ui/icon-button.slint";
    export component DisabledControlProbe inherits Window {
        background: white;
        Button { x: 16px; y: 16px; width: 64px; background: black; enabled: false; }
        Button { x: 112px; y: 16px; width: 64px; background: black; }
        IconButton {
            x: 16px; y: 80px; background: black; icon-color: white;
            icon: @image-url("../../assets/icons/rename.svg"); enabled: false;
        }
        IconButton {
            x: 112px; y: 80px; background: black; icon-color: white;
            icon: @image-url("../../assets/icons/rename.svg");
        }
    }
}

#[test]
fn disabled_controls_keep_their_dimmed_colours() {
    std::thread::spawn(|| {
        let platform = snapshot::install().unwrap();
        let ui = DisabledControlProbe::new().unwrap();
        ui.show().unwrap();
        let pixels = snapshot::render(&platform, (200, 128)).unwrap();
        let pixel = |x: usize, y: usize| {
            let p = pixels.as_slice()[y * 200 + x];
            (p.r, p.g, p.b)
        };
        assert_eq!(pixel(32, 24), (153, 153, 153));
        assert_eq!(pixel(128, 24), (0, 0, 0));
        assert_eq!(pixel(20, 84), (153, 153, 153));
        assert_eq!(pixel(116, 84), (0, 0, 0));
        let mut icon_ink = 0;
        for y in 86..106 {
            for x in 118..138 {
                if pixel(x, y) == (255, 255, 255) {
                    icon_ink += 1;
                    let dimmed = pixel(x - 96, y);
                    assert!(dimmed.0 > 153 && dimmed.0 < 255);
                    assert_eq!(dimmed.0, dimmed.1);
                    assert_eq!(dimmed.0, dimmed.2);
                }
            }
        }
        assert!(icon_ink > 5, "idle icon has no fully coloured ink");
    })
    .join()
    .unwrap();
}

#[test]
fn virtual_history_extent_does_not_depend_on_following() {
    std::thread::spawn(|| {
        let _platform = crate::snapshot::install().unwrap();
        let ui = window::create_app_window().unwrap();
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ConversationState>().set_history_virtual(true);
        // Mixed heights make the list's height estimate sensitive to any row change.
        ui.global::<ConversationState>().set_messages(
            Rc::new(slint::VecModel::from(
                (0..100_u64)
                    .map(|i| MessageRow {
                        id: i.to_string().into(),
                        body: "word ".repeat(1 + (i as usize * 37) % 90).into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        let frame = || {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        };
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        for _ in 0..10 {
            frame();
        }
        ui.invoke_history_jump(-100000.);
        for _ in 0..10 {
            frame();
        }
        let c = ui.global::<ConversationState>();
        assert!(c.get_following());
        let gap = |c: &ConversationState| c.get_reading_viewport().extent + c.get_history_y();
        let before = gap(&c);
        // Just past the follow threshold: the Latest pill appears.
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(600., 400.),
        });
        ui.window().dispatch_event(WindowEvent::PointerScrolled {
            position: slint::LogicalPosition::new(600., 400.),
            delta_x: 0.,
            delta_y: 40.,
        });
        for _ in 0..5 {
            frame();
        }
        assert!(!c.get_following());
        let after = gap(&c);
        assert!(
            (after - before - 40.).abs() < 1.,
            "a 40 px scroll left the bottom {after} px away (was {before})"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn small_wheel_steps_leave_the_bottom_of_a_virtual_history() {
    std::thread::spawn(|| {
        let _platform = crate::snapshot::install().unwrap();
        let ui = window::create_app_window().unwrap();
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<ConversationState>().set_history_virtual(true);
        ui.global::<ConversationState>().set_messages(
            Rc::new(slint::VecModel::from(
                (0..100_u64)
                    .map(|i| MessageRow {
                        id: i.to_string().into(),
                        body: "word ".repeat(1 + (i as usize * 37) % 90).into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        let frame = || {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        };
        ui.show().unwrap();
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        for _ in 0..10 {
            frame();
        }
        ui.invoke_history_jump(-100000.);
        for _ in 0..10 {
            frame();
        }
        let c = ui.global::<ConversationState>();
        assert!(c.get_following());
        let gap = || c.get_reading_viewport().extent + c.get_history_y();
        // Touchpads deliver many small deltas; each stays within the follow threshold.
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(600., 400.),
        });
        for _ in 0..10 {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(600., 400.),
                delta_x: 0.,
                delta_y: 3.,
            });
            frame();
        }
        assert!(
            gap() > 25.,
            "small steps were pulled back to the bottom: {} px away",
            gap()
        );
        assert!(!c.get_following());
    })
    .join()
    .unwrap();
}

fn setup_mixed_virtual_chat() -> (
    Rc<slint::platform::software_renderer::MinimalSoftwareWindow>,
    AppWindow,
    Runtime,
    Worker,
) {
    let platform = crate::snapshot::install().unwrap();
    let fake = sen::backend::FakeBackend::canned();
    let chat = ChatId("mixed-media".into());
    fake.add_chat(ChatInput {
        id: chat.clone(),
        title: "Mixed media".into(),
        is_group: true,
        member_count: Some(7),
        last_message_id: Some(ServerId::new("8078").unwrap()),
        ..Default::default()
    });
    let asset = sen::backend::FakeBackend::asset(false);
    let rows: Vec<_> = (0..78_usize)
        .map(|i| {
            let mut m =
                sen::backend::FakeBackend::message("mixed-media", 8001 + i as i64, "", i % 3 == 0);
            m.sender_id = if m.outgoing {
                "self".into()
            } else {
                format!("user-{}", i % 4)
            };
            m.body = if i == 0 {
                Content::text("M00 start")
            } else if i == 77 {
                Content::text("M77 end")
            } else {
                match i % 18 {
                    8..=12 => Content::Photo {
                        asset: Some(asset.clone()),
                        size: Some((800, 600)),
                        album_count: None,
                        caption: None,
                    },
                    13 => Content::Video {
                        duration: Some(15),
                        asset: Some(asset.clone()),
                        preview: Some(asset.clone()),
                        album_count: None,
                        caption: None,
                    },
                    14 => Content::Sticker {
                        pkg: "1".into(),
                        id: "1".into(),
                        ver: None,
                        asset: Some(asset.clone()),
                        text: None,
                    },
                    _ => Content::text(format!("M{i:02} {}", "hello ".repeat(1 + (i * 5) % 14))),
                }
            };
            m
        })
        .collect();
    fake.set_page(chat.clone(), rows);
    let (ui, runtime, worker) = test_window(fake, |d, worker, _| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while d.state.connection != Connection::Online || !d.state.chats.contains_key(&chat) {
            d.state.apply(
                worker
                    .deltas
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap(),
            );
        }
    });
    ui.show().unwrap();
    ui.window().set_size(slint::LogicalSize::new(980., 720.));
    runtime.update(|d| {
        d.state.profile.mid = "self".into();
        d.open_conversation(&ui, chat.clone());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let done = runtime.update(|d| {
            while let Ok(delta) = worker.deltas.try_recv() {
                d.apply_batch(&ui, [delta]);
            }
            !d.state.window_loading && d.state.messages.len() == 78
        });
        if done {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "mixed chat did not load in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Reopen once all 78 rows are in the local store so the initial window activates virtualization.
    runtime.update(|d| {
        d.open_conversation(&ui, chat.clone());
    });
    loop {
        let done = runtime.update(|d| {
            while let Ok(delta) = worker.deltas.try_recv() {
                d.apply_batch(&ui, [delta]);
            }
            !d.state.window_loading && d.state.messages.len() == 78
        });
        if done {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "mixed chat did not reload in time"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..10 {
        slint::platform::update_timers_and_animations();
        let _ = ui.window().take_snapshot();
    }
    (platform, ui, runtime, worker)
}

#[test]
fn virtual_scrollbar_drag_is_monotonic_across_mixed_media() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::PointerEventButton;
        let (_platform, ui, runtime, _worker) = setup_mixed_virtual_chat();
        let frame = || {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        };
        let history_track = || {
            ElementHandle::find_by_element_id(&ui, "Pane::track")
                .find(|e| e.absolute_position().x > 900. && e.size().height > 100.)
                .expect("history scrollbar track missing")
        };
        let history_thumb = || {
            ElementHandle::find_by_element_id(&ui, "Pane::thumb")
                .find(|e| e.absolute_position().x > 900. && e.size().height > 0.)
                .expect("history scrollbar thumb missing")
        };
        let top_row = || {
            runtime.update(|d| {
                let c = ui.global::<ConversationState>();
                let r = c.get_reading();
                let ext = c.get_reading_viewport().extent;
                let s = d.history.virtual_scroll.current_s(r.y, ext + r.height);
                d.history.virtual_scroll.row_at(s)
            })
        };

        let track = history_track();
        let track_pos = track.absolute_position();
        let track_size = track.size();
        let thumb = history_thumb();
        let initial_thumb_h = thumb.size().height;
        let thumb_pos = thumb.absolute_position();
        let x = thumb_pos.x + thumb.size().width / 2.;
        let bottom_pointer_y = thumb_pos.y + initial_thumb_h / 2.;
        let top_pointer_y = track_pos.y + initial_thumb_h / 2.;

        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(x, bottom_pointer_y),
        });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: slint::LogicalPosition::new(x, bottom_pointer_y),
            button: PointerEventButton::Left,
        });
        frame();

        let mut prev_thumb_y = history_thumb().absolute_position().y;
        let mut prev_row = top_row();
        assert!(
            prev_row > 60,
            "expected to start near bottom, got row {prev_row}"
        );

        let steps = 40;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let py = bottom_pointer_y + (top_pointer_y - bottom_pointer_y) * t;
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(x, py),
            });
            frame();
            let th = history_thumb();
            assert!(
                (th.size().height - initial_thumb_h).abs() < 0.5,
                "thumb height changed during upward drag at step {step}: {} vs {initial_thumb_h}",
                th.size().height
            );
            let ty = th.absolute_position().y;
            assert!(
                ty <= prev_thumb_y + 0.5,
                "thumb jumped down during upward drag at step {step}: {ty} > {prev_thumb_y}"
            );
            prev_thumb_y = ty;
            let row = top_row();
            assert!(
                row <= prev_row,
                "top row jumped down during upward drag at step {step}: {row} > {prev_row}"
            );
            prev_row = row;
        }
        assert_eq!(prev_row, 0, "upward drag did not reach top");
        assert!(
            ElementHandle::find_by_element_id(&ui, "Message::body")
                .any(|e| e.accessible_value().is_some_and(|v| v == "M00 start")),
            "top message M00 start not visible after dragging to top"
        );

        let bottom_target_y = track_pos.y + track_size.height - initial_thumb_h / 2.;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let py = top_pointer_y + (bottom_target_y - top_pointer_y) * t;
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(x, py),
            });
            frame();
            let th = history_thumb();
            assert!(
                (th.size().height - initial_thumb_h).abs() < 0.5,
                "thumb height changed during downward drag at step {step}: {} vs {initial_thumb_h}",
                th.size().height
            );
            let ty = th.absolute_position().y;
            assert!(
                ty + 0.5 >= prev_thumb_y,
                "thumb jumped up during downward drag at step {step}: {ty} < {prev_thumb_y}"
            );
            prev_thumb_y = ty;
            let row = top_row();
            assert!(
                row >= prev_row,
                "top row jumped up during downward drag at step {step}: {row} < {prev_row}"
            );
            prev_row = row;
        }

        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(x, bottom_target_y),
            button: PointerEventButton::Left,
        });
        frame();
        assert!(
            ui.global::<ConversationState>().get_following(),
            "releasing thumb at bottom did not resume following"
        );
        assert!(
            ElementHandle::find_by_element_id(&ui, "Message::body")
                .any(|e| e.accessible_value().is_some_and(|v| v == "M77 end")),
            "bottom message M77 end not visible after dragging to bottom"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn latest_button_does_not_blink_when_scrolling_mixed_media() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        let (_platform, ui, _runtime, _worker) = setup_mixed_virtual_chat();
        let frame = || {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        };
        let c = ui.global::<ConversationState>();
        assert!(c.get_following());
        assert!(!visible(&ui, "Latest"));

        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(600., 400.),
        });
        let mut left_bottom = false;
        for step in 0..80 {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(600., 400.),
                delta_x: 0.,
                delta_y: 40.,
            });
            frame();
            if !c.get_following() {
                left_bottom = true;
            }
            if left_bottom {
                assert!(
                    !c.get_following(),
                    "following blinked back to true at wheel step {step}"
                );
                assert!(
                    visible(&ui, "Latest"),
                    "Latest button blinked off at wheel step {step}"
                );
            }
        }
        assert!(left_bottom, "wheel scrolling never left the bottom");

        c.set_window_loading(true);
        frame();
        assert!(
            !visible(&ui, "Latest"),
            "Latest button stayed visible while window-loading was true"
        );
        c.set_window_loading(false);
        frame();
        assert!(visible(&ui, "Latest"));

        c.invoke_latest();
        for step in 0..6 {
            frame();
            assert!(
                c.get_following(),
                "following blinked off after Latest at settle frame {step}"
            );
            assert!(
                !visible(&ui, "Latest"),
                "Latest button blinked back on at settle frame {step}"
            );
        }
        assert!(
            ElementHandle::find_by_element_id(&ui, "Message::body")
                .any(|e| e.accessible_value().is_some_and(|v| v == "M77 end")),
            "Latest did not reach bottom message M77 end"
        );
    })
    .join()
    .unwrap();
}

#[test]
fn virtual_scrollbar_has_no_bottom_ghost_flickers() {
    std::thread::spawn(|| {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::PointerEventButton;
        let (_platform, ui, runtime, _worker) = setup_mixed_virtual_chat();
        let history_track = || {
            ElementHandle::find_by_element_id(&ui, "Pane::track")
                .find(|e| e.absolute_position().x > 900. && e.size().height > 100.)
                .expect("history scrollbar track missing")
        };
        let history_thumb = || {
            ElementHandle::find_by_element_id(&ui, "Pane::thumb")
                .find(|e| e.absolute_position().x > 900. && e.size().height > 0.)
                .expect("history scrollbar thumb missing")
        };
        let top_row = || {
            runtime.update(|d| {
                let c = ui.global::<ConversationState>();
                let r = c.get_reading();
                let ext = c.get_reading_viewport().extent;
                let s = d.history.virtual_scroll.current_s(r.y, ext + r.height);
                d.history.virtual_scroll.row_at(s)
            })
        };

        let track = history_track();
        let track_pos = track.absolute_position();
        let track_size = track.size();
        let thumb_h = history_thumb().size().height;
        let travel = (track_size.height - thumb_h).max(1.);
        let c = ui.global::<ConversationState>();
        let sample = |context: &str| {
            let _ = ui.window().take_snapshot();
            let ratio_a = c.get_scroll_ratio();
            let thumb_ratio_a =
                ((history_thumb().absolute_position().y - track_pos.y) / travel).clamp(0., 1.);
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
            let ratio_b = c.get_scroll_ratio();
            let thumb_ratio_b =
                ((history_thumb().absolute_position().y - track_pos.y) / travel).clamp(0., 1.);
            assert!(
                (ratio_a - ratio_b).abs() <= 0.15,
                "{context}: in-frame scroll-ratio jump {ratio_a} -> {ratio_b}"
            );
            assert!(
                (thumb_ratio_a - thumb_ratio_b).abs() <= 0.15,
                "{context}: in-frame thumb ratio jump {thumb_ratio_a} -> {thumb_ratio_b}"
            );
            [(ratio_a, thumb_ratio_a), (ratio_b, thumb_ratio_b)]
        };

        // 1. Wheel scroll UP from bottom: once below 0.90, never spike to >= 0.95 or jump down > 0.08.
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(600., 400.),
        });
        let mut prev_ratio = c.get_scroll_ratio();
        let mut left_bottom = false;
        for step in 0..80 {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(600., 400.),
                delta_x: 0.,
                delta_y: 80.,
            });
            for (phase, (r, tr)) in sample(&format!("wheel up {step}")).into_iter().enumerate() {
                if r < 0.90 {
                    left_bottom = true;
                }
                if left_bottom {
                    assert!(
                        r < 0.95 && tr < 0.95,
                        "wheel up ghost bottom flicker at step {step} phase {phase}: ratio={r}, thumb={tr}"
                    );
                    assert!(
                        r <= prev_ratio + 0.08 && tr <= prev_ratio + 0.08,
                        "wheel up jumped down at step {step} phase {phase}: prev={prev_ratio}, ratio={r}, thumb={tr}"
                    );
                }
                prev_ratio = r;
            }
        }
        assert!(left_bottom, "wheel scroll up did not leave bottom");

        // 2. Scroll to top, then wheel scroll DOWN: while top_row < 55, never spike to >= 0.95 or jump > 0.08.
        c.invoke_history_jump(0.);
        for _ in 0..5 {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        }
        prev_ratio = c.get_scroll_ratio();
        assert!(prev_ratio <= 0.05, "jump(0) did not reach top: {prev_ratio}");
        for step in 0..80 {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(600., 400.),
                delta_x: 0.,
                delta_y: -80.,
            });
            let current_top = top_row();
            for (phase, (r, tr)) in sample(&format!("wheel down {step}")).into_iter().enumerate() {
                if current_top < 55 {
                    assert!(
                        r < 0.95 && tr < 0.95,
                        "wheel down ghost bottom flicker at step {step} phase {phase} (top_row={current_top}): ratio={r}, thumb={tr}"
                    );
                    assert!(
                        r <= prev_ratio + 0.08 && tr <= prev_ratio + 0.08,
                        "wheel down jumped ahead at step {step} phase {phase} (top_row={current_top}): prev={prev_ratio}, ratio={r}, thumb={tr}"
                    );
                }
                prev_ratio = r;
            }
        }

        // 3. Track click at ~30% from bottom, and track click at ~60% from top.
        c.invoke_latest();
        for _ in 0..6 {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        }
        assert!(c.get_following());
        let track_x = track_pos.x + track_size.width / 2.;
        let click_30_y = track_pos.y + thumb_h / 2. + travel * 0.30;
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(track_x, click_30_y),
        });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: slint::LogicalPosition::new(track_x, click_30_y),
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(track_x, click_30_y),
            button: PointerEventButton::Left,
        });
        for settle in 0..6 {
            for (phase, (r, tr)) in sample(&format!("track click 30% settle {settle}"))
                .into_iter()
                .enumerate()
            {
                assert!(
                    r > 0.05 && r < 0.95 && tr > 0.05 && tr < 0.95,
                    "track click 30% flickered to endpoint at settle {settle} phase {phase}: ratio={r}, thumb={tr}"
                );
            }
        }

        c.invoke_history_jump(0.);
        for _ in 0..6 {
            slint::platform::update_timers_and_animations();
            let _ = ui.window().take_snapshot();
        }
        let click_60_y = track_pos.y + thumb_h / 2. + travel * 0.60;
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(track_x, click_60_y),
        });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: slint::LogicalPosition::new(track_x, click_60_y),
            button: PointerEventButton::Left,
        });
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(track_x, click_60_y),
            button: PointerEventButton::Left,
        });
        for settle in 0..6 {
            for (phase, (r, tr)) in sample(&format!("track click 60% settle {settle}"))
                .into_iter()
                .enumerate()
            {
                assert!(
                    r > 0.05 && r < 0.95 && tr > 0.05 && tr < 0.95,
                    "track click 60% flickered to endpoint at settle {settle} phase {phase}: ratio={r}, thumb={tr}"
                );
            }
        }

        // 4. Drag thumb from ~60% to ~40% and release; verify no bottom flicker on release or settle.
        let thumb_now = history_thumb();
        let drag_start_y = thumb_now.absolute_position().y + thumb_now.size().height / 2.;
        let drag_target_y = track_pos.y + thumb_h / 2. + travel * 0.40;
        ui.window().dispatch_event(WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(track_x, drag_start_y),
        });
        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: slint::LogicalPosition::new(track_x, drag_start_y),
            button: PointerEventButton::Left,
        });
        let _ = sample("drag start");
        for step in 1..=10 {
            let py = drag_start_y + (drag_target_y - drag_start_y) * (step as f32 / 10.);
            ui.window().dispatch_event(WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(track_x, py),
            });
            for (phase, (r, tr)) in sample(&format!("drag step {step}")).into_iter().enumerate() {
                assert!(
                    r < 0.95 && tr < 0.95,
                    "drag step {step} phase {phase} flickered to bottom: ratio={r}, thumb={tr}"
                );
            }
        }
        ui.window().dispatch_event(WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(track_x, drag_target_y),
            button: PointerEventButton::Left,
        });
        for settle in 0..6 {
            for (phase, (r, tr)) in sample(&format!("drag release settle {settle}"))
                .into_iter()
                .enumerate()
            {
                assert!(
                    r < 0.95 && tr < 0.95,
                    "drag release flickered to bottom at settle {settle} phase {phase}: ratio={r}, thumb={tr}"
                );
            }
        }
    })
    .join()
    .unwrap();
}

#[test]
fn draft_scroll_and_clipboard() {
    std::thread::spawn(|| {
        use slint::platform::Key;
        i_slint_backend_testing::init_no_event_loop();
        let (ui, _runtime, _worker) =
            test_window(sen::backend::FakeBackend::canned(), |d, _, ui| {
                d.state.select(ChatId("chat".into()));
                d.render(ui);
            });
        ui.global::<ShellState>().set_show_conversation(true);
        ui.global::<AttachmentState>().on_paste_attachment(|| false);
        ui.window().set_size(slint::LogicalSize::new(980., 720.));
        ui.show().unwrap();
        ui.invoke_focus_composer();
        let composer = ui.global::<ComposerState>();
        for (text, select, copy, cut, paste) in [
            ("абсде", "a", "c", "x", "v"),
            ("абсUде", "a", "c", "x", "v"),
            ("абсде", "ф", "с", "ч", "м"),
        ] {
            press(&ui, text);
            let ctrl = |key: &str| chord(&ui, Key::Control, key.into());
            ctrl(select);
            ctrl(cut);
            assert_eq!(composer.get_draft(), "");
            ctrl(paste);
            assert_eq!(composer.get_draft(), text);
            ctrl(select);
            ctrl(copy);
            press(&ui, "replacement");
            ctrl(select);
            ctrl(paste);
            assert_eq!(composer.get_draft(), text);
            ctrl(select);
        }
        use slint::platform::PointerEventButton;
        let input = element(&ui, "Message draft");
        slint::platform::update_timers_and_animations();
        let menu = |label: &str| {
            input.mock_single_click(PointerEventButton::Right);
            slint::platform::update_timers_and_animations();
            element(&ui, label).mock_single_click(PointerEventButton::Left);
            slint::platform::update_timers_and_animations();
        };
        menu("Cut");
        assert_eq!(composer.get_draft(), "");
        menu("Paste");
        assert_eq!(composer.get_draft(), "абсде");
        menu("Select All");
        let top = input.absolute_position();
        let bottom = top.y + input.size().height;
        press(&ui, "line\n".repeat(18));
        slint::platform::update_timers_and_animations();
        let tail = input.absolute_position();
        assert!(tail.y + input.size().height <= bottom + 1.);
        let scroll = |delta_y| {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(top.x + 10., top.y + 5.),
                delta_x: 0.,
                delta_y,
            })
        };
        scroll(80.);
        assert!(input.absolute_position().y > tail.y);
        scroll(-800.);
        assert_eq!(input.absolute_position(), tail);
    })
    .join()
    .unwrap();
}

#[test]
fn photos_and_stickers_align_flush_with_bubbles_and_timestamps() {
    std::thread::spawn(|| {
        let window = snapshot::install().unwrap();
        let ui = create_app_window().unwrap();
        window.set_size(slint::PhysicalSize::new(980, 1200));
        ui.global::<ConversationState>().set_has_chat(true);
        ui.global::<ShellState>().set_show_conversation(true);

        let image = |w: u32, h: u32| {
            let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
            buf.make_mut_slice()
                .fill(slint::Rgba8Pixel::new(60, 140, 200, 255));
            slint::Image::from_rgba8(buf)
        };
        let landscape = image(300, 200); // 3:2 -> 270x180
        let portrait = image(200, 300); // 2:3 -> 120x180
        let sticker_img = image(80, 120); // 2:3 -> 80x120 inside 120x120 slot

        let text_row = |id: &str, body: &str, outgoing: bool, time: &str| MessageRow {
            id: id.into(),
            kind: MessageKind::Text,
            body: body.into(),
            accessible_label: body.into(),
            outgoing,
            run_position: RunPosition::Single,
            clock: "12:00".into(),
            time: time.into(),
            ..Default::default()
        };
        let media_row =
            |id: &str, kind: MessageKind, outgoing: bool, time: &str, pic: Option<slint::Image>| {
                MessageRow {
                    id: id.into(),
                    kind,
                    body: if kind == MessageKind::Sticker {
                        "Sticker · [sticker]".into()
                    } else {
                        "Photo".into()
                    },
                    image_key: id.into(),
                    outgoing,
                    run_position: RunPosition::Single,
                    clock: "12:00".into(),
                    time: time.into(),
                    has_picture: pic.is_some(),
                    picture: pic.unwrap_or_default(),
                    ..Default::default()
                }
            };

        let rows = Rc::new(slint::VecModel::from(vec![
            text_row("in-text", "Incoming text", false, "t-in-text"),
            media_row(
                "in-land",
                MessageKind::Photo,
                false,
                "t-in-land",
                Some(landscape.clone()),
            ),
            media_row(
                "in-port",
                MessageKind::Photo,
                false,
                "t-in-port",
                Some(portrait.clone()),
            ),
            media_row(
                "in-sticker",
                MessageKind::Sticker,
                false,
                "t-in-sticker",
                None,
            ),
            text_row("out-text", "Outgoing text", true, "t-out-text"),
            media_row(
                "out-port",
                MessageKind::Photo,
                true,
                "t-out-port",
                Some(portrait.clone()),
            ),
            media_row(
                "out-sticker",
                MessageKind::Sticker,
                true,
                "t-out-sticker",
                Some(sticker_img.clone()),
            ),
        ]));
        ui.global::<ConversationState>()
            .set_messages(ModelRc::from(rows.clone()));
        ui.show().unwrap();
        ui.invoke_history_jump(0.0);
        snapshot::render(&window, (980, 1200)).unwrap();

        let by_label = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&ui, label)
                .collect::<Vec<_>>()
        };

        // Record incoming sticker timestamp before its image arrives.
        let in_sticker_time_before = by_label("t-in-sticker")[0].absolute_position();

        // Now deliver the incoming sticker image and re-render.
        rows.set_row_data(
            3,
            media_row(
                "in-sticker",
                MessageKind::Sticker,
                false,
                "t-in-sticker",
                Some(sticker_img.clone()),
            ),
        );
        snapshot::render(&window, (980, 1200)).unwrap();

        let in_sticker_time_after = by_label("t-in-sticker")[0].absolute_position();
        assert_eq!(
            in_sticker_time_before, in_sticker_time_after,
            "sticker timestamp moved when image loaded"
        );

        let in_text = &by_label("Incoming text")[0];
        let out_text = &by_label("Outgoing text")[0];
        // TextInput sits inside 12px horizontal bubble padding.
        let in_bubble_left = in_text.absolute_position().x - 12.0;
        let out_bubble_right = out_text.absolute_position().x + out_text.size().width + 12.0;

        let mut photos = by_label("Photo preview");
        photos.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
        assert_eq!(photos.len(), 3);
        let (in_land, in_port, out_port) = (&photos[0], &photos[1], &photos[2]);

        let mut stickers = by_label("Sticker");
        stickers.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
        assert_eq!(stickers.len(), 2);
        let (in_sticker, out_sticker) = (&stickers[0], &stickers[1]);

        // Incoming images align flush with the incoming bubble's left edge.
        for (name, el) in [
            ("in-land", in_land),
            ("in-port", in_port),
            ("in-sticker", in_sticker),
        ] {
            assert!(
                (el.absolute_position().x - in_bubble_left).abs() <= 1.0,
                "{name} left edge {} != bubble left {in_bubble_left}",
                el.absolute_position().x
            );
        }

        // Outgoing images align flush with the outgoing bubble's right edge.
        for (name, el) in [("out-port", out_port), ("out-sticker", out_sticker)] {
            let right = el.absolute_position().x + el.size().width;
            assert!(
                (right - out_bubble_right).abs() <= 1.0,
                "{name} right edge {right} != bubble right {out_bubble_right}"
            );
        }

        // Outgoing time-content includes a 16px delivery icon + 2px spacing after the Text.
        let in_text_ts = &by_label("t-in-text")[0];
        let in_text_gap =
            in_text_ts.absolute_position().x - (in_bubble_left + in_text.size().width + 24.0);
        let out_text_ts = &by_label("t-out-text")[0];
        let out_text_gap = (out_bubble_right - (out_text.size().width + 24.0))
            - (out_text_ts.absolute_position().x + out_text_ts.size().width);

        // Photo timestamps sit adjacent horizontally and flush at the bottom edge vertically.
        for (name, el, time_label, outgoing) in [
            ("in-land", in_land, "t-in-land", false),
            ("in-port", in_port, "t-in-port", false),
            ("out-port", out_port, "t-out-port", true),
        ] {
            let ts = &by_label(time_label)[0];
            let el_bottom = el.absolute_position().y + el.size().height;
            let ts_bottom = ts.absolute_position().y + ts.size().height;
            assert!(
                (ts_bottom - el_bottom).abs() <= 4.0,
                "{name} timestamp bottom {ts_bottom} not flush with image bottom {el_bottom}"
            );
            let gap = if outgoing {
                el.absolute_position().x - (ts.absolute_position().x + ts.size().width)
            } else {
                ts.absolute_position().x - (el.absolute_position().x + el.size().width)
            };
            let expected = if outgoing { out_text_gap } else { in_text_gap };
            assert!(
                (gap - expected).abs() <= 2.0,
                "{name} timestamp gap {gap}px != text bubble gap {expected}px"
            );
        }

        // Sticker timestamps sit beside the reserved 120px slot and flush at the bottom edge.
        for (name, el, time_label, outgoing) in [
            ("in-sticker", in_sticker, "t-in-sticker", false),
            ("out-sticker", out_sticker, "t-out-sticker", true),
        ] {
            let ts = &by_label(time_label)[0];
            let el_bottom = el.absolute_position().y + el.size().height;
            let ts_bottom = ts.absolute_position().y + ts.size().height;
            assert!(
                (ts_bottom - el_bottom).abs() <= 4.0,
                "{name} timestamp bottom {ts_bottom} not flush with image bottom {el_bottom}"
            );
            let gap = if outgoing {
                (el.absolute_position().x + el.size().width - 120.0)
                    - (ts.absolute_position().x + ts.size().width)
            } else {
                ts.absolute_position().x - (el.absolute_position().x + 120.0)
            };
            let expected = if outgoing { out_text_gap } else { in_text_gap };
            assert!(
                (gap - expected).abs() <= 2.0,
                "{name} timestamp gap from 120px slot {gap}px != text bubble gap {expected}px"
            );
        }
    })
    .join()
    .unwrap();
}
