//! Official account Rich (imagemap) metadata reduced to a banner asset and
//! normalized interactive regions.
use super::assets::Asset;
use crate::store::{Content, RichAction, RichArea};
use serde_json::Value;

const MAX_AREAS: usize = 64;

fn nonempty(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn finite_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

pub fn parse(message: &Value) -> Content {
    let metadata = &message["contentMetadata"];
    let alt_text = nonempty(&metadata["ALT_TEXT"])
        .or_else(|| nonempty(&message["text"]))
        .unwrap_or_else(|| "Rich message".to_owned());
    let asset = Asset::rich(message);
    let source = &metadata["MARKUP_JSON"];
    let parsed;
    let markup = if let Some(raw) = source.as_str() {
        parsed = serde_json::from_str(raw).unwrap_or(Value::Null);
        &parsed
    } else {
        source
    };

    let canvas = &markup["canvas"];
    let cw = finite_number(&canvas["width"]).filter(|n| *n > 0.0);
    let ch = finite_number(&canvas["height"]).filter(|n| *n > 0.0);
    let size = cw.zip(ch).and_then(|(w, h)| {
        let w = w.round();
        let h = h.round();
        (w >= 1.0 && h >= 1.0 && w <= u32::MAX as f64 && h <= u32::MAX as f64)
            .then_some((w as u32, h as u32))
    });

    let mut areas = Vec::new();
    if let (Some(cw), Some(ch)) = (cw, ch)
        && let Some(scenes) = markup["scenes"].as_object()
    {
        let scene = nonempty(&canvas["initialScene"])
            .and_then(|name| scenes.get(&name))
            .or_else(|| scenes.get("scene1"))
            .or_else(|| scenes.values().next());
        let actions = markup["actions"].as_object();
        if let (Some(listeners), Some(actions)) = (
            scene.and_then(|s| s["listeners"].as_array()),
            actions,
        ) {
            for listener in listeners {
                if areas.len() >= MAX_AREAS {
                    break;
                }
                if let Some(kind) = listener["type"].as_str()
                    && kind != "touch"
                {
                    continue;
                }
                let Some(params) = listener["params"].as_array() else {
                    continue;
                };
                if params.len() < 4 {
                    continue;
                }
                let (Some(px), Some(py), Some(pw), Some(ph)) = (
                    finite_number(&params[0]),
                    finite_number(&params[1]),
                    finite_number(&params[2]),
                    finite_number(&params[3]),
                ) else {
                    continue;
                };
                if pw <= 0.0 || ph <= 0.0 {
                    continue;
                }
                let x1 = px.clamp(0.0, cw);
                let y1 = py.clamp(0.0, ch);
                let x2 = (px + pw).clamp(0.0, cw);
                let y2 = (py + ph).clamp(0.0, ch);
                if x2 <= x1 || y2 <= y1 {
                    continue;
                }
                let Some(action_id) = listener["action"].as_str() else {
                    continue;
                };
                let Some(action) = actions.get(action_id) else {
                    continue;
                };
                let parsed_action = match action["type"].as_str().unwrap_or_default() {
                    "web" | "uri" => {
                        let uri = nonempty(&action["params"]["linkUri"])
                            .or_else(|| nonempty(&action["linkUri"]))
                            .or_else(|| nonempty(&action["uri"]));
                        let Some(url) = uri.filter(|u| {
                            url::Url::parse(u)
                                .is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
                        }) else {
                            continue;
                        };
                        let label =
                            nonempty(&action["text"]).or_else(|| nonempty(&action["label"]));
                        (label, RichAction::Uri { url })
                    }
                    "sendMessage" | "message" => {
                        let Some(text) = nonempty(&action["params"]["text"])
                            .or_else(|| nonempty(&action["text"]))
                        else {
                            continue;
                        };
                        let label =
                            nonempty(&action["text"]).or_else(|| nonempty(&action["label"]));
                        (label, RichAction::Message { text })
                    }
                    _ => continue,
                };
                areas.push(RichArea {
                    x: (x1 / cw) as f32,
                    y: (y1 / ch) as f32,
                    w: ((x2 - x1) / cw) as f32,
                    h: ((y2 - y1) / ch) as f32,
                    label: parsed_action.0,
                    action: parsed_action.1,
                });
            }
        }
    }

    Content::Rich {
        alt_text,
        asset,
        size,
        areas,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_string_and_object_markup_with_web_and_send_message_actions() {
        let markup = json!({
            "canvas": {"width": 1040, "height": 1040, "initialScene": "main"},
            "actions": {
                "a_web": {"type": "web", "text": "Open shop", "params": {"linkUri": "https://example.org/promo"}},
                "a_scheme": {"type": "web", "text": "App", "params": {"linkUri": "line://app/foo"}},
                "a_js": {"type": "uri", "text": "Bad", "params": {"linkUri": "javascript:alert(1)"}},
                "a_msg": {"type": "sendMessage", "text": "Track order", "params": {"text": "TRACK-123"}},
                "a_msg2": {"type": "message", "text": "Help"},
                "a_unknown": {"type": "future", "text": "Skip"}
            },
            "scenes": {
                "main": {
                    "listeners": [
                        {"type": "touch", "action": "a_web", "params": [-100, 0, 620, 520]},
                        {"type": "touch", "action": "a_scheme", "params": [0, 0, 520, 520]},
                        {"type": "touch", "action": "a_js", "params": [0, 0, 520, 520]},
                        {"action": "a_msg", "params": [520, 520, 700, 520]},
                        {"type": "touch", "action": "a_msg2", "params": [0, 520, 520, 520]},
                        {"type": "hover", "action": "a_web", "params": [0, 0, 100, 100]},
                        {"type": "touch", "action": "a_web", "params": [0, 0, 0, 100]},
                        {"type": "touch", "action": "a_unknown", "params": [0, 0, 100, 100]},
                        {"type": "touch", "action": "missing", "params": [0, 0, 100, 100]}
                    ]
                }
            }
        });
        for encoded in [markup.clone(), json!(markup.to_string())] {
            let content = parse(&json!({
                "id": "42",
                "contentType": 17,
                "contentMetadata": {
                    "ALT_TEXT": "Campaign banner",
                    "DOWNLOAD_URL": "https://oamm.line-scdn.net/abc/123",
                    "MARKUP_JSON": encoded
                }
            }));
            let Content::Rich {
                alt_text,
                asset,
                size,
                areas,
            } = content
            else {
                panic!("expected Content::Rich");
            };
            assert_eq!(alt_text, "Campaign banner");
            assert_eq!(size, Some((1040, 1040)));
            let asset = asset.unwrap();
            assert_eq!(asset.kind(), "photo");
            assert_eq!(asset.failure(), None);
            assert_eq!(
                asset.original().unwrap().key(),
                Asset::rich(&json!({
                    "contentMetadata": {"DOWNLOAD_URL": "https://oamm.line-scdn.net/abc/123/700"}
                }))
                .unwrap()
                .original()
                .unwrap()
                .key()
            );
            assert_eq!(areas.len(), 3);
            assert_eq!(areas[0].x, 0.0);
            assert_eq!(areas[0].w, 0.5);
            assert_eq!(areas[0].h, 0.5);
            assert_eq!(areas[0].label.as_deref(), Some("Open shop"));
            assert_eq!(
                areas[0].action,
                RichAction::Uri {
                    url: "https://example.org/promo".into()
                }
            );
            assert_eq!(areas[1].x, 0.5);
            assert_eq!(areas[1].y, 0.5);
            assert_eq!(areas[1].w, 0.5);
            assert_eq!(areas[1].h, 0.5);
            assert_eq!(areas[1].label.as_deref(), Some("Track order"));
            assert_eq!(
                areas[1].action,
                RichAction::Message {
                    text: "TRACK-123".into()
                }
            );
            assert_eq!(
                areas[2].action,
                RichAction::Message {
                    text: "Help".into()
                }
            );
        }
    }

    #[test]
    fn falls_back_without_markup_or_download_url() {
        let content = parse(&json!({
            "contentType": 17,
            "text": "Fallback text",
            "contentMetadata": {"MARKUP_JSON": "{bad json"}
        }));
        assert_eq!(
            content,
            Content::Rich {
                alt_text: "Fallback text".into(),
                asset: None,
                size: None,
                areas: vec![],
            }
        );
        let default_alt = parse(&json!({"contentType": 17, "contentMetadata": {}}));
        assert_eq!(
            default_alt,
            Content::Rich {
                alt_text: "Rich message".into(),
                asset: None,
                size: None,
                areas: vec![],
            }
        );
    }
}
