//! StatusNotifierItem and dbusmenu; all desktop calls run on the tray worker.
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::JoinHandle,
    time::Duration,
};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Str, Value};
const OPEN: i32 = 1;
const MUTE: i32 = 2;
const QUIT: i32 = 3;
const MENU_ITEMS: [i32; 3] = [OPEN, MUTE, QUIT];
#[derive(Clone, Debug)]
pub(crate) enum Event {
    Available(bool),
    Open(Option<String>),
    Mute,
    Quit,
}
enum Command {
    ActivationToken(String),
    Event(Event),
    NewIcon,
    Refresh,
    Stop,
    HostChanged,
}
struct Item {
    commands: SyncSender<Command>,
    unread: Arc<AtomicBool>,
}
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "Communications"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        crate::desktop_env::desktop_integration::APP_ID
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "閃"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_name(&self) -> &str {
        if self.unread.load(Ordering::Relaxed) {
            "org.senclient.Sen-unread"
        } else {
            crate::desktop_env::desktop_integration::APP_ID
        }
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/MenuBar").unwrap()
    }
    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }
    fn provide_xdg_activation_token(&self, token: String) {
        let _ = self.commands.try_send(Command::ActivationToken(token));
    }
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.commands.try_send(Command::Event(Event::Open(None)));
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.commands.try_send(Command::Event(Event::Open(None)));
    }
    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}
}
struct Menu {
    commands: SyncSender<Command>,
    muted: Arc<AtomicBool>,
}
type Properties = HashMap<String, OwnedValue>;
type Layout = (i32, Properties, Vec<OwnedValue>);
impl Menu {
    fn properties(&self, id: i32) -> Properties {
        let label = match id {
            OPEN => "Open",
            MUTE => {
                if self.muted.load(Ordering::Relaxed) {
                    "Unmute"
                } else {
                    "Mute"
                }
            }
            QUIT => "Quit",
            _ => "",
        };
        let mut properties = HashMap::from([
            ("label".into(), Str::from(label).into()),
            ("enabled".into(), true.into()),
            ("visible".into(), true.into()),
        ]);
        if id == 0 {
            properties.insert("children-display".into(), Str::from("submenu").into());
        }
        if id == MUTE {
            properties.insert("toggle-type".into(), Str::from("checkmark").into());
            properties.insert(
                "toggle-state".into(),
                i32::from(self.muted.load(Ordering::Relaxed)).into(),
            );
        }
        properties
    }
    fn activate(&self, id: i32, event: &str) {
        if event != "clicked" {
            return;
        }
        let action = match id {
            OPEN => Event::Open(None),
            MUTE => Event::Mute,
            QUIT => Event::Quit,
            _ => return,
        };
        let _ = self.commands.try_send(Command::Event(action));
    }
}
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, Layout) {
        let children = if parent_id == 0 && recursion_depth != 0 {
            MENU_ITEMS
                .into_iter()
                .filter_map(|id| {
                    Value::from((id, self.properties(id), Vec::<OwnedValue>::new()))
                        .try_to_owned()
                        .ok()
                })
                .collect()
        } else {
            Vec::new()
        };
        (1, (parent_id, self.properties(parent_id), children))
    }
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        ids.into_iter()
            .map(|id| (id, self.properties(id)))
            .collect()
    }
    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<OwnedValue> {
        self.properties(id)
            .remove(name)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown menu property".into()))
    }
    fn event(&self, id: i32, event_id: &str, _data: OwnedValue, _timestamp: u32) {
        self.activate(id, event_id);
    }
    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event, _, _) in events {
            self.activate(id, &event);
        }
        Vec::new()
    }
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}
fn register(connection: &zbus::blocking::Connection) -> bool {
    let Ok(watcher) = zbus::blocking::Proxy::new(
        connection,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    ) else {
        return false;
    };
    watcher
        .call::<_, _, ()>("RegisterStatusNotifierItem", &("/StatusNotifierItem",))
        .is_ok()
        && watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .unwrap_or(false)
}
fn watch_host(
    connection: &zbus::blocking::Connection,
    commands: SyncSender<Command>,
) -> Vec<JoinHandle<()>> {
    let rules = [
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.DBus")
            .unwrap()
            .member("NameOwnerChanged")
            .unwrap()
            .arg(0, "org.kde.StatusNotifierWatcher")
            .unwrap()
            .build(),
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.kde.StatusNotifierWatcher")
            .unwrap()
            .build(),
    ];
    rules
        .into_iter()
        .filter_map(|rule| {
            let messages =
                zbus::blocking::MessageIterator::for_match_rule(rule, connection, Some(16)).ok()?;
            let commands = commands.clone();
            std::thread::Builder::new()
                .name("desktop-tray-host".into())
                .spawn(move || {
                    for message in messages.flatten() {
                        let header = message.header();
                        let member = header.member().map(|member| member.as_str());
                        if matches!(
                            member,
                            Some(
                                "NameOwnerChanged"
                                    | "StatusNotifierHostRegistered"
                                    | "StatusNotifierHostUnregistered"
                            )
                        ) {
                            let _ = commands.try_send(Command::HostChanged);
                        }
                    }
                })
                .ok()
        })
        .collect()
}
pub(crate) struct Tray {
    commands: SyncSender<Command>,
    unread: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Tray {
    pub(crate) fn start(handler: impl Fn(Event) + Send + 'static) -> Self {
        let (commands, receiver) = mpsc::sync_channel(32);
        let unread = Arc::new(AtomicBool::new(false));
        let icon_unread = unread.clone();
        let muted = Arc::new(AtomicBool::new(false));
        let mute = muted.clone();
        let methods = commands.clone();
        let host_events = commands.clone();
        let worker = std::thread::Builder::new()
            .name("desktop-tray".into())
            .spawn(move || {
                let connection = (|| {
                    let connection = zbus::blocking::connection::Builder::session()?
                        .method_timeout(Duration::from_secs(2))
                        .serve_at(
                            "/StatusNotifierItem",
                            Item {
                                commands: methods.clone(),
                                unread: icon_unread,
                            },
                        )?
                        .serve_at(
                            "/MenuBar",
                            Menu {
                                commands: methods,
                                muted: mute,
                            },
                        )?
                        .build()?;
                    Ok::<_, zbus::Error>(connection)
                })();
                let Ok(connection) = connection else {
                    handler(Event::Available(false));
                    return;
                };
                let listeners = watch_host(&connection, host_events);
                handler(Event::Available(register(&connection)));
                let mut token = None;
                let mut revision = 1u32;
                while let Ok(command) = receiver.recv() {
                    match command {
                        Command::ActivationToken(value) => token = Some(value),
                        Command::Event(Event::Open(_)) => handler(Event::Open(token.take())),
                        Command::Event(event) => {
                            token = None;
                            handler(event);
                        }
                        Command::NewIcon => {
                            let _ = connection.emit_signal(
                                None::<&str>,
                                "/StatusNotifierItem",
                                "org.kde.StatusNotifierItem",
                                "NewIcon",
                                &(),
                            );
                        }
                        Command::Refresh => {
                            revision = revision.wrapping_add(1);
                            let _ = connection.emit_signal(
                                None::<&str>,
                                "/MenuBar",
                                "com.canonical.dbusmenu",
                                "LayoutUpdated",
                                &(revision, 0i32),
                            );
                        }
                        Command::Stop => break,
                        Command::HostChanged => {
                            handler(Event::Available(register(&connection)));
                        }
                    }
                }
                let _ = connection.close();
                for listener in listeners {
                    let _ = listener.join();
                }
            })
            .expect("tray thread could not start");
        Self {
            commands,
            unread,
            muted,
            worker: Some(worker),
        }
    }
    pub(crate) fn set_unread(&self, unread: bool) {
        if self.unread.swap(unread, Ordering::Relaxed) != unread {
            let _ = self.commands.try_send(Command::NewIcon);
        }
    }
    pub(crate) fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
        let _ = self.commands.try_send(Command::Refresh);
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Watcher {
        host: Arc<AtomicBool>,
        registered: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    }
    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.host.load(Ordering::Relaxed)
        }
        fn register_status_notifier_item(
            &self,
            service: &str,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) {
            self.registered
                .lock()
                .unwrap()
                .push((header.sender().unwrap().to_string(), service.into()));
        }
    }
    #[test]
    #[ignore = "requires a private dbus-run-session"]
    fn synthetic_tray_menu_and_host_loss_contract() {
        assert_eq!(
            std::env::var("SEN_TEST_BUS").as_deref(),
            Ok("1"),
            "contract tests require SEN_TEST_BUS=1 on a private session bus"
        );
        let host = Arc::new(AtomicBool::new(true));
        let registered = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server = zbus::blocking::connection::Builder::session()
            .unwrap()
            .serve_at(
                "/StatusNotifierWatcher",
                Watcher {
                    host: host.clone(),
                    registered: registered.clone(),
                },
            )
            .unwrap()
            .name("org.kde.StatusNotifierWatcher")
            .unwrap()
            .build()
            .unwrap();
        let (sender, events) = mpsc::channel();
        let tray = Tray::start(move |event| {
            let _ = sender.send(event);
        });
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Available(true)
        ));
        assert_eq!(
            registered.lock().unwrap().len(),
            1,
            "registered the tray twice"
        );
        let (service, path) = registered.lock().unwrap()[0].clone();
        assert_eq!(path, "/StatusNotifierItem");
        let item: zbus::blocking::Proxy = zbus::blocking::proxy::Builder::new(&server)
            .destination(service.as_str())
            .unwrap()
            .path(path.as_str())
            .unwrap()
            .interface("org.kde.StatusNotifierItem")
            .unwrap()
            .uncached_properties(&["IconName"])
            .build()
            .unwrap();
        assert_eq!(
            item.get_property::<String>("Id").unwrap(),
            crate::desktop_env::desktop_integration::APP_ID
        );
        {
            let mut changes = item.receive_signal("NewIcon").unwrap();
            let app_id = crate::desktop_env::desktop_integration::APP_ID;
            assert_eq!(item.get_property::<String>("IconName").unwrap(), app_id);
            let unread_icon = format!("{app_id}-unread");
            for (unread, expected) in [(true, unread_icon.as_str()), (false, app_id)] {
                tray.set_unread(unread);
                changes.next().unwrap();
                assert_eq!(item.get_property::<String>("IconName").unwrap(), expected);
            }
        }
        item.call::<_, _, ()>("ProvideXdgActivationToken", &("tray-token",))
            .unwrap();
        item.call::<_, _, ()>("Activate", &(0i32, 0i32)).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Open(Some(token)) if token == "tray-token"
        ));
        let menu = zbus::blocking::Proxy::new(
            &server,
            service.as_str(),
            "/MenuBar",
            "com.canonical.dbusmenu",
        )
        .unwrap();
        let (_, layout): (u32, Layout) = menu
            .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
            .unwrap();
        assert_eq!(layout.2.len(), 3);
        menu.call::<_, _, ()>("Event", &(OPEN, "clicked", OwnedValue::from(0i32), 0u32))
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Open(None)
        ));
        menu.call::<_, _, ()>("Event", &(2i32, "clicked", OwnedValue::from(0i32), 0u32))
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Mute
        ));
        tray.set_muted(true);
        let mut properties: Vec<(i32, Properties)> = menu
            .call("GetGroupProperties", &(vec![2i32], Vec::<String>::new()))
            .unwrap();
        assert_eq!(
            String::try_from(properties[0].1.remove("label").unwrap()).unwrap(),
            "Unmute"
        );
        menu.call::<_, _, ()>("Event", &(3i32, "clicked", OwnedValue::from(0i32), 0u32))
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Quit
        ));
        host.store(false, Ordering::Relaxed);
        server
            .emit_signal(
                None::<&str>,
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
                "StatusNotifierHostUnregistered",
                &(),
            )
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Available(false)
        ));
        host.store(true, Ordering::Relaxed);
        server
            .emit_signal(
                None::<&str>,
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
                "StatusNotifierHostRegistered",
                &(),
            )
            .unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Available(true)
        ));
        item.call::<_, _, ()>("Activate", &(0i32, 0i32)).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Open(None)
        ));
        let stopped = std::time::Instant::now();
        drop(tray);
        assert!(stopped.elapsed() < Duration::from_secs(3));
        let _ = server.close();
    }
}
