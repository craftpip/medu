//! Keep one player per Linux desktop session and forward subsequent launches.
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use slint::ComponentHandle;

// Under the app ID (pe.boniface.medu), the one name a Flatpak may own without extra permissions.
const NAME: &str = "pe.boniface.medu";
const PATH: &str = "/pe/boniface/medu";
const INTERFACE: &str = "pe.boniface.medu.Activation";

#[derive(Default)]
struct State {
    ready: AtomicBool,
    pending: Mutex<Option<String>>,
}

struct Activation(Arc<State>);

#[zbus::interface(name = "pe.boniface.medu.Activation")]
impl Activation {
    fn activate(&self, token: &str) {
        *self.0.pending.lock().unwrap() = Some(token.to_owned());
        if self.0.ready.load(Ordering::Acquire) {
            schedule_activation(self.0.clone());
        }
    }
}

fn schedule_activation(state: Arc<State>) {
    let _ = slint::invoke_from_event_loop(move || {
        let token = state.pending.lock().unwrap().take();
        if let Some(token) = token {
            crate::with_app(|app| {
                app.show_main();
                let weak = app.ui.as_weak();
                let _ = slint::spawn_local(async move {
                    use slint::winit_030::WinitWindowAccessor;
                    let Some(ui) = weak.upgrade() else { return };
                    if let Ok(window) = ui.window().winit_window().await {
                        if !activate_wayland(&window, &token) {
                            window.focus_window();
                            window.request_user_attention(Some(slint::winit_030::winit::window::UserAttentionType::Informational));
                        }
                    }
                });
            });
        }
    });
}

// A launcher-provided token permits an existing Wayland surface to be raised.
// winit's focus_window() is deliberately a no-op on Wayland.
fn activate_wayland(window: &slint::winit_030::winit::window::Window, token: &str) -> bool {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_client::{backend::{Backend, ObjectId}, globals::{registry_queue_init, GlobalListContents}, protocol::{wl_registry, wl_surface::WlSurface}, Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    struct State;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }
    wayland_client::delegate_noop!(State: ignore XdgActivationV1);

    if token.is_empty() { return false; }
    let activate = || -> Option<()> {
        let display = window.display_handle().ok()?;
        let surface = window.window_handle().ok()?;
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (display.as_raw(), surface.as_raw()) else {
            return None;
        };
        // Both handles are borrowed from the live winit window for this entire call.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let surface_id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.ok()?;
        let surface = WlSurface::from_id(&connection, surface_id).ok()?;
        let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
        let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        activation.activate(token.to_owned(), &surface);
        activation.destroy();
        connection.flush().ok()?;
        Some(())
    };
    activate().is_some()
}

pub struct Instance {
    // Owning this connection keeps the bus name and activation service alive.
    _connection: zbus::blocking::Connection,
    state: Arc<State>,
}

impl Instance {
    pub fn ready(&self) {
        self.state.ready.store(true, Ordering::Release);
        if self.state.pending.lock().unwrap().is_some() {
            schedule_activation(self.state.clone());
        }
    }
}

pub fn start() -> zbus::Result<Option<Instance>> {
    // A second copy (see config::instance) is its own instance, under its own name.
    let name = match crate::config::instance() { Some(i) => format!("{NAME}.{i}"), None => NAME.to_owned() };
    start_with_token(&name, std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default())
}

fn start_with_token(name: &str, token: String) -> zbus::Result<Option<Instance>> {
    let state = Arc::new(State::default());
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(PATH, Activation(state.clone()))?
        .build()?;
    match connection.request_name_with_flags(name, zbus::fdo::RequestNameFlags::DoNotQueue.into()) {
        Ok(_) => Ok(Some(Instance { _connection: connection, state })),
        Err(zbus::Error::NameTaken) => {
            connection.call_method(Some(name), PATH, Some(INTERFACE), "Activate", &(token,))?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_signals_existing_instance() {
        // A private name, so a real running player neither breaks nor receives this test.
        let name = format!("{NAME}.Test{}", std::process::id());
        let name = name.as_str();
        let first = start_with_token(name, String::new()).unwrap().expect("first launch owns the name");
        assert!(start_with_token(name, "activation-token".into()).unwrap().is_none(), "second launch must not create a player");
        assert_eq!(first.state.pending.lock().unwrap().as_deref(), Some("activation-token"), "the activation token must reach the first instance");
        drop(first);
        assert!(start_with_token(name, String::new()).unwrap().is_some(), "a new player can start after the first exits");
    }
}
