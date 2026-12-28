use super::Asset;
use crate::*;

pub(crate) fn install(ui: &AppWindow) {
    let auth = ui.global::<AuthState>();
    let detail = ui.global::<DetailState>();
    let new_chat = ui.global::<NewChatState>();
    detail.on_action_text(|action, running| {
        let (idle, busy) = match action {
            DetailAction::Rename => ("Rename", "Renaming…"),
            DetailAction::EditName => ("Edit name", "Saving…"),
            DetailAction::EditStatus => ("Edit status message", "Saving…"),
            DetailAction::Add => ("Add friend", "Adding…"),
            DetailAction::Leave => ("Leave group", "Leaving…"),
            DetailAction::Mute => ("Notifications", "Updating…"),
            DetailAction::MemberChat => ("Chat", "Chat"),
            DetailAction::None => ("", ""),
        };
        if action == running { busy } else { idle }.into()
    });
    detail.on_profile_edit_limit(profile_edit_limit);
    detail.on_profile_edit_count(|value| value.encode_utf16().count() as i32);
    detail.on_profile_edit_valid(|action, value| {
        (action != DetailAction::EditName || !value.trim().is_empty())
            && value.encode_utf16().count() <= profile_edit_limit(action) as usize
    });
    detail.on_profile_edit_value(|action, value| {
        let mut count = 0;
        value
            .chars()
            .take_while(|c| {
                count += c.len_utf16();
                count <= profile_edit_limit(action) as usize
            })
            .collect::<String>()
            .into()
    });
    auth.on_status_text(|pin, stage, busy, phase| {
        if !pin.is_empty() {
            text::WAITING_FOR_PIN.into()
        } else if busy && stage.is_empty() {
            text::PREPARING_SIGN_IN.into()
        } else if busy || phase == AuthPhase::SignedIn {
            stage
        } else {
            "".into()
        }
    });
    new_chat.on_submit_text(|busy, uncertain, count| {
        if busy {
            "Creating…"
        } else if uncertain {
            "Check Chats"
        } else if count > 1 {
            "Create group"
        } else {
            "Chat"
        }
        .into()
    });
}

fn profile_edit_limit(action: DetailAction) -> i32 {
    match action {
        DetailAction::EditStatus => 500,
        _ => 20,
    }
}

pub struct EmojiView {
    pub span: sen::store::InlineEmoji,
    pub image_key: String,
}
impl EmojiView {
    pub(crate) fn new(span: sen::store::InlineEmoji) -> Self {
        let image_key = Asset::inline_emoji(&span)
            .map(|a| a.key())
            .unwrap_or_default();
        Self { span, image_key }
    }
}

thread_local! {
    static CLOCK: std::cell::Cell<fn() -> i64> = const { std::cell::Cell::new(system_millis) };
}
fn system_millis() -> i64 {
    chrono::Local::now().timestamp_millis()
}
pub(crate) fn now_millis() -> i64 {
    CLOCK.with(|clock| (clock.get())())
}
#[cfg(any(test, feature = "demo"))]
pub(crate) fn set_clock(clock: fn() -> i64) {
    CLOCK.with(|current| current.set(clock));
}

pub(crate) fn name_initial(name: &str) -> slint::SharedString {
    unicode_segmentation::UnicodeSegmentation::graphemes(name, true)
        .next()
        .unwrap_or("·")
        .into()
}

pub(crate) fn unread_badge(count: i32) -> slint::SharedString {
    if count > 999 {
        "999+".into()
    } else {
        count.to_string().into()
    }
}

pub(crate) fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub(crate) fn display_time(timestamp: i64) -> String {
    if timestamp <= 0 || timestamp == i64::MAX {
        return String::new();
    }
    chrono::DateTime::from_timestamp_millis(timestamp)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%Y/%m/%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
pub(crate) fn list_time(timestamp: i64) -> String {
    relative_time(timestamp, now_millis())
}
/// Format a list timestamp using calendar boundaries in the desktop timezone.
pub(crate) fn relative_time(timestamp: i64, now: i64) -> String {
    use chrono::Datelike;
    let Some((time, today)) = calendar_pair(timestamp, now) else {
        return String::new();
    };
    let date = time.date_naive();
    let current = today.date_naive();
    let age = current.signed_duration_since(date).num_days();
    if age == 0 {
        time.format("%H:%M").to_string()
    } else if age > 0
        && date >= current - chrono::Duration::days(current.weekday().num_days_from_monday().into())
    {
        time.format("%a").to_string()
    } else if date.year() == current.year() {
        time.format("%-m/%-d").to_string()
    } else {
        time.format("%Y/%-m/%-d").to_string()
    }
}

pub(crate) fn day_label(timestamp: i64, now: i64) -> String {
    let Some((time, today)) = calendar_pair(timestamp, now) else {
        return String::new();
    };
    let age = today
        .date_naive()
        .signed_duration_since(time.date_naive())
        .num_days();
    match age {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => time.format("%A %-m/%-d").to_string(),
        _ => time.format("%Y/%-m/%-d").to_string(),
    }
}

/// Names for media without a sender's file name: `sen_video_20261029_153012`.
/// No spaces, so the files are easy to handle from a shell.
pub(crate) fn generated_name(kind: &str, timestamp: i64) -> String {
    match local_time(timestamp) {
        Some(time) => format!("sen_{kind}_{}", time.format("%Y%m%d_%H%M%S")),
        None => format!("sen_{kind}"),
    }
}

pub(super) fn local_time(timestamp: i64) -> Option<chrono::DateTime<chrono::Local>> {
    if timestamp <= 0 || timestamp == i64::MAX {
        return None;
    }
    Some(chrono::DateTime::from_timestamp_millis(timestamp)?.with_timezone(&chrono::Local))
}

fn calendar_pair(
    timestamp: i64,
    now: i64,
) -> Option<(
    chrono::DateTime<chrono::Local>,
    chrono::DateTime<chrono::Local>,
)> {
    Some((local_time(timestamp)?, local_time(now)?))
}

/// Compact labels shared by previews, notifications and the composer reply bar.
pub(crate) fn kind_label(content: &Content) -> (MessageKind, String) {
    use MessageKind::*;
    match content {
        Content::Text { text, .. } => (Text, text.clone()),
        Content::Flex { alt_text, .. } => (Flex, alt_text.clone()),
        Content::Rich { alt_text, .. } => (Rich, alt_text.clone()),
        Content::Photo { .. } => (Photo, "Photo".into()),
        Content::Video { .. } => (Video, "Video".into()),
        Content::Voice { .. } => (Voice, "Voice message".into()),
        Content::Sticker { .. } => (Sticker, "Sticker".into()),
        Content::File { name, .. } => (
            File,
            name.as_ref()
                .map(|n| format!("File · {n}"))
                .unwrap_or_else(|| "File".into()),
        ),
        Content::Contact { name, .. } => (
            Contact,
            crate::presenter::names::nonblank(name.as_deref())
                .map(|n| format!("Contact · {n}"))
                .unwrap_or_else(|| crate::presenter::names::CONTACT.into()),
        ),
        Content::Location { .. } => (Location, "Location".into()),
        Content::System { text, .. } => (System, text.clone().unwrap_or_default()),
        Content::Withdrawn => (Withdrawn, "Message unsent".into()),
        Content::Undecryptable => (Undecryptable, "Couldn't decrypt this message".into()),
        Content::Unknown { .. } => (Unknown, "This message type isn't supported yet".into()),
    }
}

/// Full row text for display, accessibility and copy.
pub(crate) fn message_text(content: &Content) -> (MessageKind, String) {
    let (kind, mut body) = kind_label(content);
    match content {
        Content::Flex { lines, .. } if !lines.is_empty() => body = lines.join("\n"),
        Content::Rich {
            alt_text,
            asset: None,
            areas,
            ..
        } => {
            let mut lines = vec![alt_text.clone()];
            for area in areas {
                if let sen::store::RichAction::Uri { url } = &area.action {
                    if let Some(label) = area.label.as_deref().filter(|l| !l.is_empty()) {
                        lines.push(label.to_owned());
                    }
                    lines.push(url.clone());
                }
            }
            body = lines.join("\n");
        }
        Content::System { .. } if !sen::system_events::displayable(content) => {
            return (
                MessageKind::Unknown,
                "This message type isn't supported yet".into(),
            );
        }
        Content::Photo {
            album_count,
            caption,
            ..
        }
        | Content::Video {
            album_count,
            caption,
            ..
        } => {
            if let Some(count) = album_count {
                body = format!("Album · {count} items");
            }
            if let Some(caption) = caption {
                body = format!("{body} · {caption}");
            }
        }
        Content::Sticker {
            text: Some(text), ..
        } => body = format!("{body} · {text}"),
        Content::File {
            name: Some(name), ..
        }
        | Content::Contact {
            name: Some(name), ..
        } => {
            body = name.clone();
        }
        _ => {}
    }
    (kind, body)
}

pub(crate) fn emoji_views(content: &Content) -> Vec<EmojiView> {
    content
        .spans()
        .iter()
        .cloned()
        .map(EmojiView::new)
        .collect()
}

pub(crate) const PREDEFINED_REACTIONS: [(u32, &str, &str); 6] = [
    (2, "NICE", "👍"),
    (3, "LOVE", "❤️"),
    (4, "FUN", "😆"),
    (5, "AMAZING", "😮"),
    (6, "SAD", "😢"),
    (7, "OMG", "😰"),
];

pub(crate) fn reaction_views(
    reactions: &[Reaction],
    mut actor: impl FnMut(&str) -> ReactorRow,
    own_mid: &str,
) -> Vec<ReactionRow> {
    let mut groups: Vec<(ReactionRow, Vec<ReactorRow>)> = vec![];
    for reaction in reactions {
        let (label, glyph, key) = match &reaction.kind {
            ReactionKind::Predefined(id) => {
                let (_, label, glyph) = PREDEFINED_REACTIONS
                    .iter()
                    .find(|(kind, _, _)| kind == id)
                    .copied()
                    .unwrap_or((0, "Reaction", "◌"));
                (label, glyph, String::new())
            }
            ReactionKind::Paid(asset) => (
                "Emoji",
                "",
                asset.as_ref().map(|a| a.key()).unwrap_or_default(),
            ),
        };
        let own = reaction.actor == own_mid;
        let reactor = actor(&reaction.actor);
        if let Some((group, actors)) = groups
            .iter_mut()
            .find(|(g, _)| g.label == label && g.image_key == key)
        {
            group.count += 1;
            group.own |= own;
            actors.push(reactor);
        } else {
            groups.push((
                ReactionRow {
                    id: match reaction.kind {
                        ReactionKind::Predefined(id) => id as i32,
                        ReactionKind::Paid(_) => 0,
                    },
                    glyph: glyph.into(),
                    label: label.into(),
                    image_key: key.into(),
                    count: 1,
                    own,
                    ..Default::default()
                },
                vec![reactor],
            ));
        }
    }
    groups
        .into_iter()
        .map(|(mut group, actors)| {
            group.reactors = ModelRc::new(slint::VecModel::from(actors));
            group
        })
        .collect()
}

pub(crate) fn message_row(
    m: &StoredMessage,
    system_text: Option<&str>,
    images: &super::Images,
) -> MessageRow {
    let (kind, body) = message_text(&m.body);
    let emoji = emoji_views(&m.body);
    let rich_runs = if kind == MessageKind::Text && !emoji.is_empty() {
        images.runs(crate::rich_content::run_data(m.body.as_text(), &emoji))
    } else {
        ModelRc::default()
    };
    let detail = match &m.body {
        Content::Video { duration, .. } | Content::Voice { duration, .. } => {
            duration.map(crate::presenter::format::duration)
        }
        Content::File { size, .. } => size.map(crate::presenter::format::file_size),
        Content::Flex { lines, .. } if lines.is_empty() => Some("Open on your phone".into()),
        Content::Rich {
            asset: None, areas, ..
        } if areas.is_empty() => Some("Open on your phone".into()),
        _ => None,
    }
    .unwrap_or_default();
    let (alt_text, links, rich_areas, rich_aspect) = match &m.body {
        Content::Flex {
            alt_text, links, ..
        } => (
            alt_text.clone(),
            links
                .iter()
                .map(|url| LinkRow {
                    label: url.as_str().into(),
                    url: url.as_str().into(),
                })
                .collect(),
            Vec::new(),
            0.75,
        ),
        Content::Rich {
            alt_text,
            size,
            areas,
            ..
        } => {
            let links = areas
                .iter()
                .filter_map(|area| match &area.action {
                    sen::store::RichAction::Uri { url } => Some(LinkRow {
                        label: area.label.as_deref().unwrap_or(url.as_str()).into(),
                        url: url.as_str().into(),
                    }),
                    sen::store::RichAction::Message { .. } => None,
                })
                .collect();
            let rich_areas = areas
                .iter()
                .map(|area| match &area.action {
                    sen::store::RichAction::Uri { url } => RichAreaRow {
                        x: area.x,
                        y: area.y,
                        w: area.w,
                        h: area.h,
                        label: area
                            .label
                            .as_deref()
                            .or_else(|| (!alt_text.is_empty()).then_some(alt_text.as_str()))
                            .unwrap_or(url.as_str())
                            .into(),
                        kind: RichAreaKind::Uri,
                        target: url.as_str().into(),
                    },
                    sen::store::RichAction::Message { text } => RichAreaRow {
                        x: area.x,
                        y: area.y,
                        w: area.w,
                        h: area.h,
                        label: area
                            .label
                            .as_deref()
                            .map(|l| format!("Send: {l}"))
                            .unwrap_or_else(|| format!("Send: {text}"))
                            .into(),
                        kind: RichAreaKind::Message,
                        target: text.as_str().into(),
                    },
                })
                .collect();
            let aspect = size
                .map(|(w, h)| (h as f32 / w.max(1) as f32).clamp(0.35, 1.5))
                .unwrap_or(0.75);
            (alt_text.clone(), links, rich_areas, aspect)
        }
        _ => (String::new(), Vec::new(), Vec::new(), 0.75),
    };
    MessageRow {
        alt_text: alt_text.into(),
        links: ModelRc::new(VecModel::from(links)),
        rich_fallback: kind == MessageKind::Text && !emoji.is_empty() && rich_runs.row_count() == 0,
        rich_runs,
        rich_areas: ModelRc::new(VecModel::from(rich_areas)),
        rich_aspect,
        reply_id: m
            .reply
            .as_ref()
            .map(|r| r.message_id.as_str())
            .unwrap_or_default()
            .into(),
        reply_preview: "Original message".into(),
        detail: detail.into(),
        kind,
        id: m.key.0.to_string().into(),
        sender_id: m.sender_id.clone().into(),
        body: system_text.unwrap_or(&body).into(),
        time: display_time(m.sort.sort_ts).into(),
        outgoing: m.outgoing,
        image_key: super::asset_key(m.body.image()),
        ..Default::default()
    }
}

pub(crate) fn duration(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
pub(crate) fn file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(crate) fn name_tint(id: &str, background: slint::Color, dark: bool) -> slint::Color {
    let tint = avatar_tint(id);
    if dark {
        return tint;
    }
    let luminance = |color: slint::Color| {
        [color.red(), color.green(), color.blue()]
            .into_iter()
            .zip([0.2126, 0.7152, 0.0722])
            .map(|(c, weight)| {
                let c = f64::from(c) / 255.;
                weight
                    * if c <= 0.04045 {
                        c / 12.92
                    } else {
                        ((c + 0.055) / 1.055).powf(2.4)
                    }
            })
            .sum::<f64>()
    };
    let mut factor = 1.;
    loop {
        let color = slint::Color::from_rgb_u8(
            (f64::from(tint.red()) * factor) as u8,
            (f64::from(tint.green()) * factor) as u8,
            (f64::from(tint.blue()) * factor) as u8,
        );
        if (luminance(background) + 0.05) / (luminance(color) + 0.05) >= 4.5 {
            return color;
        }
        factor *= 0.95;
    }
}

pub(crate) fn avatar_tint(id: &str) -> slint::Color {
    let hash = id.bytes().fold(0u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte as u32)
    });
    let hues = [
        0xDCCEDC, 0xC6D9E8, 0xC9DDD0, 0xE7D4BD, 0xD2D2EA, 0xE8CCD0, 0xDADDBE, 0xBEDDDA,
    ];
    let rgb = hues[hash as usize % hues.len()];
    slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub(super) fn joins(left: &StoredMessage, right: Option<&StoredMessage>) -> bool {
    let Some(right) = right else { return false };
    let a = left.sort.sort_ts;
    let b = right.sort.sort_ts;
    !matches!(left.body, Content::System { .. } | Content::Withdrawn)
        && !matches!(right.body, Content::System { .. } | Content::Withdrawn)
        && matches!(left.delivery, Delivery::Sent | Delivery::Read)
        && matches!(right.delivery, Delivery::Sent | Delivery::Read)
        && local_time(a)
            .zip(local_time(b))
            .is_some_and(|(a, b)| a.date_naive() == b.date_naive())
        && left.outgoing == right.outgoing
        && (left.outgoing || (!left.sender_id.is_empty() && left.sender_id == right.sender_id))
        && a > 0
        && b >= a
        && b - a <= 300_000
}

#[cfg(test)]
mod calendar_tests {
    use super::*;
    use chrono::TimeZone;
    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
        chrono::Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }
    #[test]
    fn list_time_uses_calendar_midnight_and_week_boundaries() {
        let now = at(2026, 10, 17, 0, 1);
        assert_eq!(relative_time(at(2026, 10, 17, 0, 0), now), "00:00");
        assert_eq!(relative_time(at(2026, 10, 16, 23, 59), now), "Fri");
        assert_eq!(relative_time(at(2026, 10, 15, 12, 0), now), "Thu");
        assert_eq!(relative_time(at(2026, 10, 11, 12, 0), now), "10/11");
        let tuesday = at(2026, 10, 20, 12, 0);
        assert_eq!(relative_time(at(2026, 10, 18, 12, 0), tuesday), "10/18");
    }
    #[test]
    fn list_time_and_dividers_handle_year_and_rolling_week_edges() {
        let now = at(2026, 1, 2, 0, 1);
        assert_eq!(relative_time(at(2026, 1, 1, 23, 59), now), "Thu");
        assert_eq!(relative_time(at(2025, 12, 30, 12, 0), now), "Tue");
        assert_eq!(relative_time(at(2025, 12, 20, 12, 0), now), "2025/12/20");
        assert_eq!(day_label(at(2026, 1, 2, 0, 0), now), "Today");
        assert_eq!(day_label(at(2026, 1, 1, 23, 59), now), "Yesterday");
        assert_eq!(day_label(at(2025, 12, 27, 12, 0), now), "Saturday 12/27");
        assert_eq!(day_label(at(2025, 12, 26, 12, 0), now), "2025/12/26");
        assert!(relative_time(0, now).is_empty());
        assert!(day_label(i64::MAX, now).is_empty());
    }
    #[test]
    fn media_metadata_uses_minutes_and_byte_units() {
        assert_eq!(duration(125000), "2:05");
        assert_eq!(file_size(1024), "1.0 KB");
        assert_eq!(file_size(12), "12 B");
    }
}
