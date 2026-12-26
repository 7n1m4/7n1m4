// SPDX-License-Identifier: MIT

//! A single opt-in connection, from listing through revocation. The compositor's
//! `activated` state is not proof of keyboard focus. No surfaces are created.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::net::{self, AddressFamily, Shutdown, SocketAddrUnix, SocketFlags, SocketType};
use wayland_client::backend::protocol::{same_interface, Argument, Message};
use wayland_client::backend::{Backend, ObjectData, ObjectId, WaylandError};
use wayland_client::protocol::{wl_callback, wl_display, wl_output, wl_registry};
use wayland_client::{Connection, Proxy};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1 as handle, zwlr_foreign_toplevel_manager_v1 as manager,
};

use super::policy::product_label;
use super::{
    now, Exclusions, Moment, Observer, ScreenError, ScreenSource, SourceKind, MAX_LABEL_BYTES,
    MAX_SOURCES,
};

type Manager = manager::ZwlrForeignToplevelManagerV1;
type Handle = handle::ZwlrForeignToplevelHandleV1;
type Event = Message<ObjectId, OwnedFd>;
type Result<T, E = ScreenError> = std::result::Result<T, E>;

const MAX_OUTPUTS: usize = u32::BITS as usize;
const MAX_WINDOWS: usize = MAX_SOURCES - MAX_OUTPUTS;
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(1);
const POLL_SLICE: Timespec = Timespec {
    tv_sec: 0,
    tv_nsec: 50_000_000,
};

/// Run only on the profile's serial observer worker. An index is meaningful
/// only inside this list on this connection, never across another discovery.
pub(super) fn run(observer: &Observer, exclusions: Exclusions) -> Result<()> {
    if observer.cancelled() {
        return Ok(());
    }
    let session = Session {
        observer,
        connection: connect()?,
        listener: Arc::new(Listener(Mutex::new(State::new(exclusions)))),
    };
    session.check()?;
    let registry: wl_registry::WlRegistry = session
        .connection
        .display()
        .send_constructor(
            wl_display::Request::GetRegistry {},
            session.listener.clone(),
        )
        .map_err(|_| ScreenError::Lost)?;
    session.sync()?;
    let (name, version) = {
        let mut state = session.state();
        state.sealed = true;
        state.manager.ok_or(ScreenError::Unsupported)?
    };
    // Some compositors send output_enter only for outputs already bound at
    // manager creation. Finish those binds before asking for any toplevels.
    session.sync()?;
    let _: Manager = bind(&registry, name, version.min(2), &session.listener)?;
    session.sync()?;
    let (sources, targets) = session.state().desk.list();
    if observer.cancelled() || !observer.list(sources) {
        return Ok(());
    }

    let mut selected = None;
    let mut reported = None;
    let mut next_ping = now() + HEARTBEAT;
    while !observer.cancelled() {
        let pending = session.state().deadline.is_some();
        if !pending {
            let start = if selected.is_none() {
                observer.authorized()
            } else {
                None
            };
            if let Some(index) = start {
                let target = targets.get(index).ok_or(ScreenError::Stale)?;
                session.state().desk.restrict(target);
                // Neither a list-time snapshot nor an in-flight ping proves the
                // selected source is still present at Start.
                session.sync()?;
                selected = Some(target);
                next_ping = now() + HEARTBEAT;
            } else if now() >= next_ping {
                // Do not block activity invalidation on a pending heartbeat.
                session.request_sync()?;
                next_ping = now() + HEARTBEAT;
            }
        }
        if let Some(target) = selected {
            let active = session.state().desk.active(target);
            if reported != Some(active) && !observer.cancelled() {
                observer.focus(active);
                reported = Some(active);
            }
        }
        session.dispatch()?;
    }
    Ok(())
}

fn connect() -> Result<Connection> {
    // The pinned Rust backend (without its optional `log` feature) still
    // traces raw event arguments under WAYLAND_DEBUG. Never consume Rune's
    // inherited socket or silently switch to a different compositor.
    if std::env::var_os("WAYLAND_DEBUG").is_some() || std::env::var_os("WAYLAND_SOCKET").is_some() {
        return Err(ScreenError::Unavailable);
    }
    let display =
        PathBuf::from(std::env::var_os("WAYLAND_DISPLAY").ok_or(ScreenError::Unavailable)?);
    let path = if display.is_absolute() {
        display
    } else {
        let directory =
            PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or(ScreenError::Unavailable)?);
        if !directory.is_absolute() || display.file_name() != Some(display.as_os_str()) {
            return Err(ScreenError::Unavailable);
        }
        directory.join(display)
    };
    let address = SocketAddrUnix::new(path.as_path()).map_err(connect_error)?;
    // Linux AF_UNIX returns EAGAIN on a full listen queue with NONBLOCK.
    let fd = net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )
    .map_err(connect_error)?;
    net::connect(&fd, &address).map_err(connect_error)?;
    Connection::from_socket(UnixStream::from(fd)).map_err(|_| ScreenError::Unavailable)
}

fn connect_error(error: rustix::io::Errno) -> ScreenError {
    match std::io::Error::from(error).kind() {
        ErrorKind::PermissionDenied => ScreenError::Denied,
        ErrorKind::TimedOut => ScreenError::Timeout,
        _ => ScreenError::Unavailable,
    }
}

fn bind<I: Proxy>(
    registry: &wl_registry::WlRegistry,
    name: u32,
    version: u32,
    listener: &Arc<Listener>,
) -> Result<I> {
    registry
        .send_constructor(
            wl_registry::Request::Bind {
                name,
                id: (I::interface(), version.min(I::interface().version)),
            },
            listener.clone(),
        )
        .map_err(|_| ScreenError::Lost)
}

struct Session<'a> {
    observer: &'a Observer,
    connection: Connection,
    listener: Arc<Listener>,
}

impl Session<'_> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.listener.0.lock().expect("single Wayland reader")
    }

    fn check(&self) -> Result<()> {
        if self.observer.cancelled() {
            return Err(ScreenError::Closed);
        }
        self.state().check_deadline(now())
    }

    fn request_sync(&self) -> Result<()> {
        self.check()?;
        self.state().deadline = Some(now() + SYNC_TIMEOUT);
        let _: wl_callback::WlCallback = self
            .connection
            .display()
            .send_constructor(wl_display::Request::Sync {}, self.listener.clone())
            .map_err(|_| ScreenError::Lost)?;
        Ok(())
    }

    fn sync(&self) -> Result<()> {
        self.request_sync()?;
        while self.state().deadline.is_some() {
            self.dispatch()?;
        }
        self.check()
    }

    fn dispatch(&self) -> Result<()> {
        self.check()?;
        let mut interest = PollFlags::IN;
        match self.connection.flush() {
            Ok(()) => {}
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
                interest |= PollFlags::OUT
            }
            Err(_) => return Err(ScreenError::Lost),
        }
        let guard = self.connection.prepare_read().ok_or(ScreenError::Lost)?;
        let mut fds = [PollFd::from_borrowed_fd(guard.connection_fd(), interest)];
        match poll(&mut fds, Some(&POLL_SLICE)) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => return Ok(()),
            Err(_) => return Err(ScreenError::Lost),
        }
        let ready = fds[0].revents();
        if ready.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) {
            return Err(ScreenError::Lost);
        }
        self.check()?;
        if ready.contains(PollFlags::IN) {
            self.state().batch = Batch::new(now());
            let read = guard.read();
            if let Some(error) = self.state().failure.take() {
                return Err(error);
            }
            match read {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => return Err(ScreenError::Lost),
            }
        }
        self.check()
    }
}

// A nonblocking backend read drains until EAGAIN. Bound even a continuously
// writable compositor, without an unbounded second queue of raw titles.
struct Batch {
    until: Moment,
    remaining: usize,
}

impl Batch {
    fn new(now: Moment) -> Self {
        Self {
            until: now + Duration::from_millis(100),
            remaining: 16_384,
        }
    }

    fn admit(&mut self, now: Moment) -> Result<()> {
        if now >= self.until {
            return Err(ScreenError::Timeout);
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(ScreenError::Unavailable)?;
        Ok(())
    }
}

// ObjectData runs synchronously on the sole reader. Keep only generation-aware
// ObjectIds in state, not proxies that would retain the listener itself.
struct Listener(Mutex<State>);

impl ObjectData for Listener {
    fn event(self: Arc<Self>, backend: &Backend, msg: Event) -> Option<Arc<dyn ObjectData>> {
        let child = msg.args.iter().any(|arg| matches!(arg, Argument::NewId(_)));
        {
            let mut state = self.0.lock().expect("single Wayland reader");
            let at = now();
            if let Err(error) = state.batch.admit(at) {
                state.failure.get_or_insert(error);
                let _ = net::shutdown(backend.poll_fd(), Shutdown::Both);
            } else if state.failure.is_none() {
                state.failure = state
                    .check_deadline(at)
                    .and_then(|()| state.event(backend, msg, &self))
                    .err();
            }
        }
        if child {
            Some(self)
        } else {
            None
        }
    }

    // Closed, Finished and global_remove invalidate authority before the
    // backend frees the corresponding object number.
    fn destroyed(&self, _: ObjectId) {}
}

struct State {
    exclusions: Exclusions,
    manager: Option<(u32, u32)>,
    sealed: bool,
    desk: Desk<ObjectId>,
    deadline: Option<Moment>,
    batch: Batch,
    failure: Option<ScreenError>,
}

impl State {
    fn new(exclusions: Exclusions) -> Self {
        Self {
            exclusions,
            manager: None,
            sealed: false,
            desk: Desk::new(),
            deadline: None,
            batch: Batch::new(now()),
            failure: None,
        }
    }

    fn check_deadline(&self, now: Moment) -> Result<()> {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return Err(ScreenError::Timeout);
        }
        Ok(())
    }

    fn event(&mut self, backend: &Backend, msg: Event, listener: &Arc<Listener>) -> Result<()> {
        // All strings in these interfaces are non-nullable. The generated
        // parser assumes that invariant, including for ignored output fields.
        if msg
            .args
            .iter()
            .any(|arg| matches!(arg, Argument::Str(None)))
        {
            return Err(ScreenError::Lost);
        }
        let conn = Connection::from_backend(backend.clone());
        let interface = msg.sender_id.interface();
        if same_interface(interface, wl_registry::WlRegistry::interface()) {
            let (registry, event) = decode::<wl_registry::WlRegistry>(&conn, msg)?;
            self.registry(&registry, event, listener)?;
        } else if same_interface(interface, wl_callback::WlCallback::interface()) {
            let (_, wl_callback::Event::Done { .. }) =
                decode::<wl_callback::WlCallback>(&conn, msg)?
            else {
                return Err(ScreenError::Lost);
            };
            self.deadline = None;
        } else if same_interface(interface, wl_output::WlOutput::interface()) {
            let (output, event) = decode::<wl_output::WlOutput>(&conn, msg)?;
            let index = self.desk.output_index(&output.id())?;
            let display = &mut self.desk.outputs[index];
            display.done = matches!(event, wl_output::Event::Done);
            if let wl_output::Event::Name { name } = event {
                if display.name.is_some() {
                    return Err(ScreenError::Lost);
                }
                display.name = connector(name);
            }
        } else if same_interface(interface, Manager::interface()) {
            match decode::<Manager>(&conn, msg)?.1 {
                manager::Event::Toplevel { toplevel } => self.desk.open(toplevel.id())?,
                _ => return Err(ScreenError::Lost), // includes Finished
            }
        } else if same_interface(interface, Handle::interface()) {
            let (window, event) = decode::<Handle>(&conn, msg)?;
            let key = window.id();
            match event {
                handle::Event::AppId { app_id } => {
                    self.desk.app(&key, &app_id, &self.exclusions)?
                }
                handle::Event::Title { title } => self
                    .desk
                    .edit(&key)?
                    .title(self.exclusions.title_allowed(&title))?,
                handle::Event::State { state } => {
                    self.desk.edit(&key)?.activated = Some(activation(&state)?)
                }
                handle::Event::OutputEnter { output } => {
                    self.desk.membership(&key, &output.id(), true)?
                }
                handle::Event::OutputLeave { output } => {
                    self.desk.membership(&key, &output.id(), false)?
                }
                handle::Event::Done => self.desk.edit(&key)?.commit(),
                handle::Event::Closed => {
                    self.desk.close(&key)?;
                    window.destroy();
                }
                _ => return Err(ScreenError::Lost),
            }
        } else {
            return Err(ScreenError::Lost);
        }
        Ok(())
    }

    fn bound_global(&self, name: u32) -> bool {
        self.manager.is_some_and(|(global, _)| global == name)
            || self.desk.outputs.iter().any(|output| output.global == name)
    }

    fn registry(
        &mut self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        listener: &Arc<Listener>,
    ) -> Result<()> {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == Manager::interface().name => {
                if self.sealed || self.manager.is_some() || self.bound_global(name) || version == 0
                {
                    return Err(ScreenError::Lost);
                }
                self.manager = Some((name, version));
            }
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == wl_output::WlOutput::interface().name => {
                // A topology change requires a new list, not a late bind that
                // could miss the initial output_enter or inherit a reused name.
                if self.sealed
                    || self.bound_global(name)
                    || version == 0
                    || self.desk.outputs.len() == MAX_OUTPUTS
                {
                    return Err(ScreenError::Lost);
                }
                let output: wl_output::WlOutput = bind(registry, name, version, listener)?;
                self.desk.outputs.push(Output {
                    global: name,
                    key: output.id(),
                    name: None,
                    done: false,
                });
            }
            wl_registry::Event::GlobalRemove { name } if self.bound_global(name) => {
                return Err(ScreenError::Lost);
            }
            _ => {}
        }
        Ok(())
    }
}

fn decode<I: Proxy>(conn: &Connection, msg: Event) -> Result<(I, I::Event)> {
    I::parse_event(conn, msg).map_err(|_| ScreenError::Lost)
}

// wl_output.name is free text, not necessarily a connector. Never substitute
// the description, geometry make/model, a global number or a made-up ordinal.
fn connector(name: String) -> Option<String> {
    if name.len() > MAX_LABEL_BYTES {
        return None;
    }
    let (prefix, port) = name.rsplit_once('-')?;
    let known = matches!(
        prefix,
        "DP" | "eDP"
            | "HDMI-A"
            | "HDMI-B"
            | "HDMI"
            | "DVI-I"
            | "DVI-D"
            | "DVI-A"
            | "VGA"
            | "LVDS"
            | "DSI"
            | "WL"
            | "X11"
            | "Virtual"
            | "VIRTUAL"
            | "HEADLESS"
    );
    (known && (1..=4).contains(&port.len()) && port.bytes().all(|c| c.is_ascii_digit()))
        .then_some(name)
}

// This protocol specifies `state` as a complete array of native-endian u32
// enum values, not a bitmask. Do not treat a malformed update as deactivation.
fn activation(bytes: &[u8]) -> Result<bool> {
    let mut flags = 0u32;
    for chunk in bytes.chunks(4) {
        let value = u32::from_ne_bytes(chunk.try_into().map_err(|_| ScreenError::Lost)?);
        let state = handle::State::try_from(value).map_err(|_| ScreenError::Lost)?;
        let bit = 1u32 << state as u32;
        if flags & bit != 0 {
            return Err(ScreenError::Lost);
        }
        flags |= bit;
    }
    let active = flags & (1 << handle::State::Activated as u32) != 0;
    if active && flags & (1 << handle::State::Minimized as u32) != 0 {
        return Err(ScreenError::Lost);
    }
    Ok(active)
}

struct Output<K> {
    global: u32,
    key: K,
    name: Option<String>,
    done: bool,
}

// A bit refers to one bound wl_output in the frozen topology, not to a
// compositor number. K is a generation-aware ObjectId on the live connection.
enum Target<K> {
    Display(usize),
    Window(K),
}

#[derive(Default)]
struct Window {
    product: Option<&'static str>,
    app_allowed: bool,
    title_allowed: bool,
    title_updated: bool,
    activated: Option<bool>,
    outputs: u32,
    done: bool,
    protected: bool,
}

impl Window {
    fn title(&mut self, allowed: bool) -> Result<()> {
        self.title_updated = true;
        self.title_allowed = allowed;
        if self.protected && !allowed {
            return Err(ScreenError::Lost);
        }
        Ok(())
    }

    fn commit(&mut self) {
        self.done = true;
        self.title_updated = false;
    }

    fn safe_label(&self) -> Option<&'static str> {
        self.product.filter(|_| {
            self.done && self.activated.is_some() && self.app_allowed && self.title_allowed
        })
    }
}

struct Desk<K> {
    outputs: Vec<Output<K>>,
    windows: HashMap<K, Window>,
}

impl<K: Eq + Hash + Clone> Desk<K> {
    fn new() -> Self {
        Self {
            outputs: Vec::new(),
            windows: HashMap::new(),
        }
    }

    fn open(&mut self, key: K) -> Result<()> {
        if self.windows.len() == MAX_WINDOWS
            || self.windows.insert(key, Window::default()).is_some()
        {
            return Err(ScreenError::Lost);
        }
        Ok(())
    }

    fn close(&mut self, key: &K) -> Result<()> {
        if self.windows.remove(key).ok_or(ScreenError::Lost)?.protected {
            return Err(ScreenError::Lost);
        }
        Ok(())
    }

    fn edit(&mut self, key: &K) -> Result<&mut Window> {
        let window = self.windows.get_mut(key).ok_or(ScreenError::Lost)?;
        window.done = false;
        Ok(window)
    }

    fn app(&mut self, key: &K, id: &str, policy: &Exclusions) -> Result<()> {
        let allowed = policy.app_label(id);
        let product = allowed.or_else(|| product_label(id));
        if product.is_some()
            && self
                .windows
                .values()
                .any(|w| w.protected && w.product == product)
        {
            return Err(ScreenError::Lost);
        }
        let window = self.edit(key)?;
        if window.protected {
            // Even a different alias for the same product is not the grant.
            return Err(ScreenError::Lost);
        }
        window.product = product;
        window.app_allowed = allowed.is_some();
        window.title_allowed &= window.title_updated;
        Ok(())
    }

    fn output_index(&self, output: &K) -> Result<usize> {
        self.outputs
            .iter()
            .position(|o| o.key == *output)
            .ok_or(ScreenError::Lost)
    }

    fn membership(&mut self, key: &K, output: &K, entered: bool) -> Result<()> {
        let bit = 1u32 << self.output_index(output)?;
        let window = self.edit(key)?;
        if (window.outputs & bit != 0) == entered {
            return Err(ScreenError::Lost);
        }
        window.outputs ^= bit;
        Ok(())
    }

    fn list(&mut self) -> (Vec<ScreenSource>, Vec<Target<K>>) {
        let mut sources = Vec::new();
        let mut targets = Vec::new();
        for (index, display) in self.outputs.iter().enumerate() {
            let Some(name) = &display.name else { continue };
            if display.done
                && !self
                    .outputs
                    .iter()
                    .enumerate()
                    .any(|(i, o)| i != index && o.name.as_ref() == Some(name))
            {
                sources.push(ScreenSource {
                    kind: SourceKind::Display,
                    label: name.clone(),
                });
                targets.push(Target::Display(index));
            }
        }
        // Count even private and excluded siblings. A user cannot distinguish
        // two windows with the same safe product label without their titles.
        let mut products = BTreeMap::new();
        for (key, window) in &mut self.windows {
            if let Some(product) = window.product {
                products
                    .entry(product)
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some((key, window)));
            }
        }
        for (key, window) in products.into_values().flatten() {
            if let Some(label) = window.safe_label() {
                window.protected = true;
                sources.push(ScreenSource {
                    kind: SourceKind::Window,
                    label: label.to_owned(),
                });
                targets.push(Target::Window(key.clone()));
            }
        }
        (sources, targets)
    }

    fn restrict(&mut self, target: &Target<K>) {
        for (key, window) in &mut self.windows {
            window.protected = matches!(target, Target::Window(selected) if selected == key);
        }
    }

    fn active(&self, target: &Target<K>) -> Option<&'static str> {
        let mut active = None;
        for (id, window) in &self.windows {
            // A partial update could invalidate activation or membership.
            // Resolve uniqueness before filtering, including private windows.
            if !window.done || (window.activated? && active.replace((id, window)).is_some()) {
                return None;
            }
        }
        let (id, window) = active?;
        match target {
            Target::Window(selected) if selected == id => window.safe_label(),
            Target::Display(index)
                if self.outputs.get(*index)?.done && window.outputs & (1u32 << *index) != 0 =>
            {
                window.safe_label()
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Exclusions {
        Exclusions::new(vec!["restricted".to_owned()]).unwrap()
    }

    fn desktop() -> Desk<u32> {
        let mut desk = Desk::new();
        for key in [1, 2] {
            desk.outputs.push(Output {
                global: key,
                key,
                name: connector(format!("DP-{key}")),
                done: true,
            });
        }
        open(&mut desk, 10, "firefox", "Welcome", true);
        desk
    }

    fn open(desk: &mut Desk<u32>, id: u32, app: &str, title: &str, active: bool) {
        let policy = policy();
        desk.open(id).unwrap();
        desk.edit(&id)
            .unwrap()
            .title(policy.title_allowed(title))
            .unwrap();
        desk.app(&id, app, &policy).unwrap();
        desk.edit(&id).unwrap().activated = Some(active);
        desk.edit(&id).unwrap().commit();
    }

    #[test]
    fn partial_or_private_updates_clear_activity() {
        let mut desk = desktop();
        let display = Target::Display(0);
        desk.membership(&10, &1, true).unwrap();
        assert_eq!(desk.active(&display), None);
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), Some("Firefox"));
        desk.edit(&10)
            .unwrap()
            .title(policy().title_allowed("Restricted document"))
            .unwrap();
        assert_eq!(desk.active(&display), None);
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), None);
        desk.edit(&10).unwrap().title(true).unwrap();
        assert_eq!(desk.active(&display), None);
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), Some("Firefox"));
        desk.app(&10, "kate", &policy()).unwrap();
        desk.edit(&10).unwrap().commit();
        assert_eq!(
            desk.active(&display),
            None,
            "no title inherited by a new app"
        );
    }

    #[test]
    fn display_requires_unique_activation_on_that_output() {
        let mut desk = desktop();
        let display = Target::Display(0);
        desk.membership(&10, &2, true).unwrap();
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), None);
        desk.membership(&10, &1, true).unwrap();
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), Some("Firefox"));
        open(&mut desk, 11, "kate", "Restricted", true);
        assert_eq!(desk.active(&display), None);
        desk.close(&11).unwrap();
        assert_eq!(desk.active(&display), Some("Firefox"));
        desk.membership(&10, &1, false).unwrap();
        assert_eq!(desk.active(&display), None);
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&display), None);
        assert_eq!(desk.active(&Target::Display(1)), Some("Firefox"));
        assert!(matches!(
            desk.membership(&10, &99, true),
            Err(ScreenError::Lost)
        ));
    }

    #[test]
    fn closed_handle_cannot_retarget_a_selection() {
        let mut desk = desktop();
        let (_, targets) = desk.list();
        let window = targets.last().unwrap();
        desk.restrict(window);
        assert_eq!(desk.active(window), Some("Firefox"));
        assert!(matches!(desk.close(&10), Err(ScreenError::Lost)));
        assert!(matches!(desk.edit(&10), Err(ScreenError::Lost)));
        open(&mut desk, 11, "firefox", "Welcome", true);
        assert_eq!(desk.active(window), None);
        assert_eq!(desk.active(&Target::Window(11)), Some("Firefox"));
    }

    #[test]
    fn ambiguous_window_labels_are_not_selectable() {
        let mut desk = desktop();
        open(&mut desk, 11, "org.mozilla.firefox", "Restricted", false);
        open(&mut desk, 12, "kate", "Editor", false);
        let (sources, _) = desk.list();
        let windows: Vec<_> = sources
            .iter()
            .filter(|s| matches!(s.kind, SourceKind::Window))
            .map(|s| s.label.as_str())
            .collect();
        assert_eq!(windows, ["Kate"]);
        // Display selection is not an assertion of unique window identity.
        desk.membership(&10, &1, true).unwrap();
        desk.edit(&10).unwrap().commit();
        assert_eq!(desk.active(&Target::Display(0)), Some("Firefox"));
        desk.edit(&10).unwrap().activated = Some(false);
        desk.edit(&10).unwrap().commit();
        desk.membership(&11, &1, true).unwrap();
        desk.edit(&11).unwrap().activated = Some(true);
        desk.edit(&11).unwrap().commit();
        assert_eq!(desk.active(&Target::Display(0)), None);
        desk.open(13).unwrap();
        assert!(matches!(
            desk.app(&13, "org.kde.kate", &policy()),
            Err(ScreenError::Lost)
        ));
    }

    #[test]
    fn chosen_window_loses_authority_on_private_title_or_app_alias_change() {
        let mut desk = desktop();
        let (_, targets) = desk.list();
        desk.restrict(targets.last().unwrap());
        assert!(matches!(
            desk.edit(&10).unwrap().title(false),
            Err(ScreenError::Lost)
        ));
        assert!(matches!(
            desk.app(&10, "org.mozilla.firefox", &policy()),
            Err(ScreenError::Lost)
        ));
    }

    #[test]
    fn malformed_activation_never_falls_back_to_a_safe_window() {
        let active = 2u32.to_ne_bytes();
        assert!(activation(&active).unwrap());
        assert!(!activation(&[]).unwrap());
        for invalid in [
            active[..3].to_vec(),
            [active, active].concat(),
            [active, 1u32.to_ne_bytes()].concat(),
            4u32.to_ne_bytes().to_vec(),
        ] {
            assert!(matches!(activation(&invalid), Err(ScreenError::Lost)));
        }
    }

    #[test]
    fn output_free_text_is_never_a_display_label() {
        assert_eq!(connector("HDMI-A-1".into()).as_deref(), Some("HDMI-A-1"));
        for name in [
            "Alice's monitor",
            "DP-42\n",
            "DP-12-secret",
            "serial-123",
            "DP-12345678",
        ] {
            assert_eq!(connector(name.into()), None);
        }
    }

    #[test]
    fn only_an_access_refusal_reports_denied() {
        use rustix::io::Errno;
        assert_eq!(connect_error(Errno::ACCESS), ScreenError::Denied);
        assert_eq!(connect_error(Errno::PERM), ScreenError::Denied);
        assert_eq!(connect_error(Errno::NOENT), ScreenError::Unavailable);
        assert_eq!(connect_error(Errno::AGAIN), ScreenError::Unavailable);
    }

    #[test]
    fn stalled_or_flooded_dispatch_revokes_the_lease() {
        let now = Duration::ZERO;
        let mut state = State::new(policy());
        state.deadline = Some(now + SYNC_TIMEOUT);
        assert!(matches!(
            state.check_deadline(now + SYNC_TIMEOUT),
            Err(ScreenError::Timeout)
        ));
        let mut batch = Batch::new(now);
        batch.remaining = 1;
        batch.admit(now).unwrap();
        assert!(matches!(batch.admit(now), Err(ScreenError::Unavailable)));
        assert!(matches!(
            Batch::new(now).admit(now + Duration::from_secs(1)),
            Err(ScreenError::Timeout)
        ));
    }
}
