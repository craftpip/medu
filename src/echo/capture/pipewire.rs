//! PipeWire capture (libpipewire through the `pipewire` crate).
//!
//! - **Everything:** one capture stream with `stream.capture.sink = true` and no
//!   target, the same as `pw-record -P stream.capture.sink=true`: the session manager
//!   links it to the default sink's monitor and moves it when the default changes.
//! - **Everything except MĒDU / One app:** a capture stream that isn't
//!   auto-connected; we watch the registry and link every matching app output node
//!   (channel by channel) to it ourselves. PipeWire mixes everything linked to an
//!   input. MĒDU's own nodes are those whose `application.process.id` is ours.
//!
//! The stream asks for 48 kHz stereo S16LE with `node.latency = 240/48000`
//! (5 ms); PipeWire converts whatever the graph runs at. The process callback
//! runs on PipeWire's real-time thread and only pushes into an `rtrb` ring.

use super::Source;
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// A PipeWire daemon is reachable (not plain PulseAudio or ALSA).
pub fn running() -> bool {
    let dir = std::env::var_os("PIPEWIRE_RUNTIME_DIR").or_else(|| std::env::var_os("XDG_RUNTIME_DIR"));
    let name = std::env::var("PIPEWIRE_REMOTE").unwrap_or_else(|_| "pipewire-0".into());
    dir.map(|d| std::path::Path::new(&d).join(name).exists()).unwrap_or(false)
}

pub struct Capture {
    quit: pw::channel::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    pub fn start(source: Source, ring: rtrb::Producer<i16>) -> anyhow::Result<Self> {
        let (quit, quit_rx) = pw::channel::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let thread = std::thread::Builder::new().name("echo-capture".into()).spawn(move || {
            let ready = ready_tx.clone();
            if let Err(e) = run(source, ring, quit_rx, ready) {
                let _ = ready_tx.send(Err(format!("{e}")));
            }
        })?;
        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(Capture { quit, thread: Some(thread) }),
            Ok(Err(e)) => anyhow::bail!("PipeWire capture: {e}"),
            Err(_) => {
                let _ = quit.send(());
                anyhow::bail!("PipeWire capture did not start")
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.quit.send(());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// What the registry tells us, for linking app outputs to our capture node.
#[derive(Default)]
struct Graph {
    own_node_name: String,
    /// Our capture node's channel count; links wait until all its input ports exist.
    channels: usize,
    own_node: Option<u32>,
    /// App output nodes: id → (matches the source, its own process id, its client).
    nodes: HashMap<u32, (bool, Option<String>, Option<u32>)>,
    /// Client id → process id. ALSA-plugin streams only carry the pid on their client.
    clients: HashMap<u32, String>,
    /// Port id → (node, is_output, channel).
    ports: HashMap<u32, (u32, bool, String)>,
    /// (output port, input port) → our link.
    links: HashMap<(u32, u32), pw::link::Link>,
}

/// Whether an app output matches the source (MĒDU's own nodes are left out separately).
fn wanted(source: &Source, props: &spa::utils::dict::DictRef) -> bool {
    if props.get(*pw::keys::MEDIA_CLASS) != Some("Stream/Output/Audio") {
        return false;
    }
    match source {
        Source::All => false,
        Source::ExceptMedu => true,
        Source::App(name) => app_name(props).as_deref() == Some(name.as_str()),
    }
}

fn app_name(props: &spa::utils::dict::DictRef) -> Option<String> {
    props
        .get(*pw::keys::APP_NAME)
        .or_else(|| props.get(*pw::keys::APP_PROCESS_BINARY))
        .or_else(|| props.get(*pw::keys::NODE_NAME))
        .map(str::to_string)
}

impl Graph {
    fn is_wanted(&self, node: u32) -> bool {
        let Some((matches, pid, client)) = self.nodes.get(&node) else { return false };
        let pid = pid.as_ref().or_else(|| client.and_then(|c| self.clients.get(&c)));
        *matches && pid.map(|p| *p != std::process::id().to_string()).unwrap_or(true)
    }

    /// Create the links that should exist and aren't there yet.
    fn reconcile(&mut self, core: &pw::core::CoreRc) {
        if std::env::var_os("CADENZA_ECHO_DEBUG").is_some() {
            let wanted: Vec<u32> = self.nodes.keys().copied().filter(|n| self.is_wanted(*n)).collect();
            eprintln!("echo graph: pid={} clients={:?} own={:?} wanted={wanted:?} all={:?} links={}", std::process::id(), self.clients, self.own_node, self.nodes.keys().collect::<Vec<_>>(), self.links.len());
        }
        let Some(own) = self.own_node else { return };
        let inputs: Vec<(u32, String)> = self.ports.iter().filter(|(_, (n, out, _))| *n == own && !out).map(|(id, (_, _, ch))| (*id, ch.clone())).collect();
        // Wait for every input port: linking while only FL exists would send FR into FL.
        if inputs.is_empty() || inputs.len() < self.channels {
            return;
        }
        let outputs: Vec<(u32, u32, String)> = self
            .ports
            .iter()
            .filter(|(_, (n, out, _))| *out && self.is_wanted(*n))
            .map(|(id, (n, _, ch))| (*id, *n, ch.clone()))
            .collect();
        for (out_port, node, ch) in outputs {
            for (in_port, in_ch) in &inputs {
                // Channel by channel; a mono app feeds both of ours.
                let fits = ch == *in_ch || ch == "MONO" || self.channels == 1;
                if !fits || self.links.contains_key(&(out_port, *in_port)) {
                    continue;
                }
                let props = properties! {
                    "link.output.node" => node.to_string(),
                    "link.output.port" => out_port.to_string(),
                    "link.input.node" => own.to_string(),
                    "link.input.port" => in_port.to_string(),
                    "object.linger" => "false",
                };
                match core.create_object::<pw::link::Link>("link-factory", &props) {
                    Ok(link) => {
                        self.links.insert((out_port, *in_port), link);
                    }
                    Err(e) => eprintln!("echo: could not link an app to the capture: {e}"),
                }
            }
        }
    }

    fn removed(&mut self, id: u32) {
        self.nodes.remove(&id);
        self.clients.remove(&id);
        if self.ports.remove(&id).is_some() {
            self.links.retain(|(o, i), _| *o != id && *i != id);
        }
        if self.own_node == Some(id) {
            self.own_node = None;
        }
    }
}

fn format_param() -> Vec<u8> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::S16LE);
    info.set_rate(48_000);
    info.set_channels(2);
    let mut position = [0u32; 64];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    info.set_position(position);
    let obj = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(obj)).expect("format pod").0.into_inner()
}

fn run(source: Source, ring: rtrb::Producer<i16>, quit: pw::channel::Receiver<()>, ready: std::sync::mpsc::Sender<Result<(), String>>) -> anyhow::Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let ml = mainloop.clone();
    let _quit = quit.attach(mainloop.loop_(), move |_| ml.quit());

    let node_name = format!("medu-echo-capture-{}", std::process::id());
    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Music",
        *pw::keys::NODE_NAME => node_name.as_str(),
        *pw::keys::NODE_DESCRIPTION => "MĒDU Echo",
        *pw::keys::APP_NAME => "MĒDU Echo",
        *pw::keys::NODE_LATENCY => "240/48000",
        "node.rate" => "1/48000",
    };
    let selective = source != Source::All;
    if selective {
        props.insert(*pw::keys::NODE_AUTOCONNECT, "false");
    } else {
        props.insert(*pw::keys::STREAM_CAPTURE_SINK, "true");
        // Testing aid: capture a given sink (e.g. a null sink) instead of the default.
        if let Ok(target) = std::env::var("CADENZA_ECHO_CAPTURE_TARGET") {
            props.insert("target.object", target);
        }
    }
    let stream = pw::stream::StreamRc::new(core.clone(), "medu-echo", props)?;
    // The capture callback runs on PipeWire's data loop; make that thread real-time so a
    // busy CPU (window animations, compositing) can't delay the capture.
    let rt = crate::audio::realtime::Promoter::default();
    let marker = rt.clone();
    let _listener = stream
        .add_local_listener_with_user_data(ring)
        .process(move |stream, ring| {
            marker.mark();
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let datas = buffer.datas_mut();
            let Some(d) = datas.first_mut() else { return };
            let (offset, size) = (d.chunk().offset() as usize, d.chunk().size() as usize);
            if let Some(bytes) = d.data() {
                let end = (offset + size).min(bytes.len());
                let bytes = &bytes[offset.min(end)..end];
                // A full ring means the network thread stalled; drop rather than block.
                for b in bytes.chunks_exact(2) {
                    if ring.push(i16::from_le_bytes([b[0], b[1]])).is_err() {
                        break;
                    }
                }
            }
        })
        .register()?;
    let param = format_param();
    let mut params = [spa::pod::Pod::from_bytes(&param).expect("pod")];
    let mut flags = pw::stream::StreamFlags::MAP_BUFFERS | pw::stream::StreamFlags::RT_PROCESS;
    if !selective {
        flags |= pw::stream::StreamFlags::AUTOCONNECT;
    }
    stream.connect(spa::utils::Direction::Input, None, flags, &mut params)?;
    rt.spawn();

    // Selective capture: link matching app outputs as they come and go.
    let graph = Rc::new(RefCell::new(Graph { own_node_name: node_name, channels: 2, ..Default::default() }));
    let registry = core.get_registry_rc()?;
    let _registry_listener = if selective {
        let (g, g2, c) = (graph.clone(), graph.clone(), core.clone());
        let src = source.clone();
        Some(
            registry
                .add_listener_local()
                .global(move |global| {
                    let Some(props) = global.props else { return };
                    let mut g = g.borrow_mut();
                    match global.type_ {
                        pw::types::ObjectType::Node => {
                            if props.get(*pw::keys::NODE_NAME) == Some(g.own_node_name.as_str()) {
                                g.own_node = Some(global.id);
                            } else if props.get(*pw::keys::MEDIA_CLASS) == Some("Stream/Output/Audio") {
                                let pid = props.get(*pw::keys::APP_PROCESS_ID).map(str::to_string);
                                let client = props.get("client.id").and_then(|c| c.parse().ok());
                                g.nodes.insert(global.id, (wanted(&src, props), pid, client));
                            }
                        }
                        pw::types::ObjectType::Client => {
                            if let Some(pid) = props.get("pipewire.sec.pid").or_else(|| props.get(*pw::keys::APP_PROCESS_ID)) {
                                g.clients.insert(global.id, pid.to_string());
                            }
                        }
                        pw::types::ObjectType::Port => {
                            let node = props.get(*pw::keys::NODE_ID).and_then(|n| n.parse().ok());
                            let out = props.get(*pw::keys::PORT_DIRECTION) == Some("out");
                            let ch = props.get(*pw::keys::AUDIO_CHANNEL).unwrap_or("MONO").to_string();
                            if let Some(node) = node {
                                g.ports.insert(global.id, (node, out, ch));
                            }
                        }
                        _ => return,
                    }
                    g.reconcile(&c);
                })
                .global_remove(move |id| g2.borrow_mut().removed(id))
                .register(),
        )
    } else {
        None
    };
    let _ = ready.send(Ok(()));
    mainloop.run();
    graph.borrow_mut().links.clear();
    let _ = stream.disconnect();
    Ok(())
}

/// Application names of the apps playing right now (not MĒDU itself).
pub fn apps() -> anyhow::Result<Vec<String>> {
    if !running() {
        return Ok(Vec::new());
    }
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let graph = Rc::new(RefCell::new(Graph::default()));
    let names = Rc::new(RefCell::new(Vec::<(u32, String)>::new()));
    let (n, g) = (names.clone(), graph.clone());
    let _l = registry
        .add_listener_local()
        .global(move |global| {
            let Some(props) = global.props else { return };
            let mut g = g.borrow_mut();
            match global.type_ {
                pw::types::ObjectType::Client => {
                    if let Some(pid) = props.get("pipewire.sec.pid").or_else(|| props.get(*pw::keys::APP_PROCESS_ID)) {
                        g.clients.insert(global.id, pid.to_string());
                    }
                }
                pw::types::ObjectType::Node if wanted(&Source::ExceptMedu, props) => {
                    let pid = props.get(*pw::keys::APP_PROCESS_ID).map(str::to_string);
                    let client = props.get("client.id").and_then(|c| c.parse().ok());
                    g.nodes.insert(global.id, (true, pid, client));
                    if let Some(name) = app_name(props) {
                        n.borrow_mut().push((global.id, name));
                    }
                }
                _ => {}
            }
        })
        .register();
    let done = Rc::new(std::cell::Cell::new(false));
    let pending = core.sync(0)?;
    let (d, ml) = (done.clone(), mainloop.clone());
    let _c = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == pw::core::PW_ID_CORE && seq == pending {
                d.set(true);
                ml.quit();
            }
        })
        .register();
    while !done.get() {
        mainloop.run();
    }
    let g = graph.borrow();
    let mut v: Vec<String> = Vec::new();
    for (id, name) in names.borrow().iter() {
        if g.is_wanted(*id) && !v.contains(name) {
            v.push(name.clone());
        }
    }
    v.sort_by_key(|s| s.to_lowercase());
    Ok(v)
}
