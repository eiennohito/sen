//! Apply a tray host's one-shot activation token to an existing Wayland surface.
//! Winit only accepts externally supplied tokens during window creation.
use slint::winit_030::winit::{
    raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle},
    window::Window,
};
use wayland_client::{
    Connection, Dispatch, Proxy,
    backend::{Backend, ObjectId},
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_surface::WlSurface},
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

struct Activation;
wayland_client::delegate_noop!(Activation: XdgActivationV1);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Activation {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &wayland_client::QueueHandle<Self>,
    ) {
    }
}

pub(super) fn activate(window: &Window, token: String) -> Option<()> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let RawWindowHandle::Wayland(surface) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: both handles belong to the borrowed winit window. All proxies and
    // the borrowed display backend are dropped before returning to its event loop.
    let (backend, id) = unsafe {
        (
            Backend::from_foreign_display(display.display.as_ptr().cast()),
            ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()).ok()?,
        )
    };
    let conn = Connection::from_backend(backend);
    let surface = WlSurface::from_id(&conn, id).ok()?;
    let (globals, queue) = registry_queue_init::<Activation>(&conn).ok()?;
    let activation = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ());
    globals.destroy();
    let activation = activation.ok()?;
    activation.activate(token, &surface);
    activation.destroy();
    conn.flush().ok()
}
