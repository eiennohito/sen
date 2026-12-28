use crate::ContentState as G;
use crate::*;

pub(super) fn install(ui: &AppWindow, actions: &Runtime) {
    global_callback!(ui, actions, G, on_retry_image, |ui, d, key| {
        d.sender.send(Intent::RetryAsset(key.to_string()));
        ui.invoke_focus_history();
    });
    global_callback!(ui, actions, G, on_send_rich_message, |_ui, d, id, text| {
        if d.state.connection != Connection::Online || text.trim().is_empty() {
            return;
        }
        let Some(key) = super::message_key(&id) else {
            return;
        };
        let Some(m) = d.state.messages.get(&key) else {
            return;
        };
        if d.state.selected.as_ref() != Some(&m.chat_id)
            || d.state
                .chats
                .get(&m.chat_id)
                .is_some_and(|c| c.chat.left)
        {
            return;
        }
        let allowed = matches!(
            &m.body,
            Content::Rich { areas, .. }
                if areas.iter().any(|area| matches!(
                    &area.action,
                    sen::store::RichAction::Message { text: area_text } if area_text == text.as_str()
                ))
        );
        if allowed {
            d.sender.send(Intent::Send {
                chat: m.chat_id.clone(),
                text: text.to_string(),
                reply: None,
            });
        }
    });
    global_callback!(ui, actions, G, on_play_video, |ui, d, id| {
        d.play_video(&ui, id.as_str());
    });
    global_callback!(ui, actions, G, on_save_file, |ui, d, id| {
        let g = ui.global::<G>();
        let Some(key) = super::message_key(&id) else {
            return;
        };
        let Some(m) = d.state.messages.get(&key) else {
            return;
        };
        if let Content::File {
            asset: Some(asset),
            name,
            ..
        } = &m.body
        {
            let asset = asset.clone();
            let name = name
                .clone()
                .unwrap_or_else(|| presenter::format::generated_name("file", m.sort.sort_ts));
            g.set_file_save_id(id.clone());
            g.set_file_save_status("".into());
            g.set_file_saving(true);
            d.sender.send(Intent::File { asset, name });
        }
    });
}
