//! The connection to fprintd, the Linux service that login programs ask for a fingerprint.
//!
//! fprintd uses libfprint's "virtual device" driver. That driver listens on a socket for lines of
//! text: `SCAN <id>` means "the finger with this id was touched". fprintd then compares the id
//! with the one it stored at enrollment.
//!
//! Whether fprintd is waiting for a finger is told by a D-Bus property, `finger-needed`. The
//! Python version asked for it three times a second; here D-Bus tells us when it changes.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, MessageIterator};
use zbus::fdo::{NameOwnerChanged, PropertiesChanged};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;

use crate::error::{Error, Result};

const FPRINTD: &str = "net.reactivated.Fprint";
const DEVICE: &str = "net.reactivated.Fprint.Device";
const MANAGER: &str = "net.reactivated.Fprint.Manager";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The sender of messages that come from the bus itself.
const BUS: &str = "org.freedesktop.DBus";
const NEEDED: &str = "finger-needed";
/// The name libfprint gives to its virtual device. Other fingerprint readers are not ours.
const VIRTUAL_DEVICE: &str = "Virtual device for debugging";

#[derive(Default)]
struct State {
    needed: bool,
    failed: bool,
    stopping: bool,
}

/// Knows at any time whether fprintd wants a finger. Copies share the same state.
#[derive(Clone, Default)]
pub struct Watcher(Arc<(Mutex<State>, Condvar)>);

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    FingerNeeded,
    /// Nothing happened during the given time.
    Nothing,
    /// The program should end.
    Stop,
}

impl Watcher {
    /// Connects to D-Bus and listens from now on, in its own thread.
    pub fn start() -> Result<Self> {
        let watcher = Watcher::default();
        let listener = Listener::connect()?;
        listener.read_current(&watcher)?;
        let shared = watcher.clone();
        thread::spawn(move || {
            listener.run(&shared);
            // It returns only if the connection is lost.
            shared.change(|s| s.failed = true);
        });
        Ok(watcher)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A thread that panicked cannot leave these three flags half changed.
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.0 .1.notify_all();
    }

    pub(crate) fn set_needed(&self, needed: bool) {
        self.change(|s| s.needed = needed);
    }

    /// Ends `wait` and makes `is_needed` false for good.
    pub fn stop(&self) {
        self.change(|s| s.stopping = true);
    }

    pub fn is_stopping(&self) -> bool {
        self.lock().stopping
    }

    pub fn is_needed(&self) -> bool {
        let s = self.lock();
        s.needed && !s.stopping && !s.failed
    }

    /// Sleeps for `time`. Returns true, and ends early, if the program should end.
    pub fn wait_for_stop(&self, time: Duration) -> bool {
        let (s, _) = self
            .0
             .1
            .wait_timeout_while(self.lock(), time, |s| !s.stopping)
            .unwrap_or_else(|e| e.into_inner());
        s.stopping
    }

    /// Sleeps until fprintd wants a finger, for at most `limit`.
    pub fn wait(&self, limit: Duration) -> Result<Event> {
        let end = Instant::now() + limit;
        let mut s = self.lock();
        loop {
            if s.stopping {
                return Ok(Event::Stop);
            }
            if s.failed {
                return Err(Error::DBus);
            }
            if s.needed {
                return Ok(Event::FingerNeeded);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Event::Nothing);
            }
            s = match self.0 .1.wait_timeout(s, left) {
                Ok((s, _)) => s,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

impl From<zbus::Error> for Error {
    fn from(_: zbus::Error) -> Self {
        Error::DBus
    }
}

struct Listener {
    connection: Connection,
    /// fprintd's own address on the bus when we started, if it was running.
    fprintd: Option<String>,
    messages: MessageIterator,
}

impl Listener {
    fn connect() -> Result<Self> {
        let connection = Connection::system()?;
        // These rules only choose what the bus forwards to us. They are no protection: any program
        // can send a signal directly to our address. `run` checks who sent it.
        let changed = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(FPRINTD)?
            .interface(PROPERTIES)?
            .member("PropertiesChanged")?
            .arg(0, DEVICE)?
            .build();
        // Tells when fprintd starts or ends.
        let owner = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BUS)?
            .member("NameOwnerChanged")?
            .arg(0, FPRINTD)?
            .build();
        let messages = MessageIterator::from(&connection);
        let bus = zbus::blocking::fdo::DBusProxy::new(&connection)?;
        bus.add_match_rule(changed).map_err(|_| Error::DBus)?;
        bus.add_match_rule(owner).map_err(|_| Error::DBus)?;
        // Only now, so that a start of fprintd in between is not missed. An error means that it is
        // not running.
        let fprintd = bus.get_name_owner(FPRINTD.try_into().map_err(|_| Error::DBus)?);
        Ok(Listener {
            connection,
            fprintd: fprintd.ok().map(|o| o.to_string()),
            messages,
        })
    }

    /// Asks once, for the case that fprintd is already waiting when we start.
    fn read_current(&self, watcher: &Watcher) -> Result<()> {
        // Errors only mean that fprintd is not running, which is normal.
        let devices: Vec<OwnedObjectPath> = self
            .call(
                "/net/reactivated/Fprint/Manager",
                MANAGER,
                "GetDevices",
                &(),
            )
            .unwrap_or_default();
        for path in devices {
            if self.is_ours(&path) {
                let needed = self.property(&path, NEEDED);
                watcher.set_needed(needed.is_ok_and(|v| *v == Value::Bool(true)));
            }
        }
        Ok(())
    }

    fn run(self, watcher: &Watcher) {
        let mut ours: Option<String> = None;
        let mut fprintd = self.fprintd.clone();
        for message in self.messages.clone() {
            let Ok(message) = message else { return };
            // The bus fills in the sender, so nobody can fake it.
            let sender = message.header().sender().map(|s| s.to_string());
            if let Some(signal) = NameOwnerChanged::from_message(message.clone()) {
                if sender.as_deref() != Some(BUS) {
                    continue;
                }
                let Ok(args) = signal.args() else { continue };
                if args.name == FPRINTD {
                    // fprintd started or ended; either way it is not waiting for a finger now.
                    ours = None;
                    fprintd = args.new_owner.as_ref().map(|o| o.to_string());
                    watcher.set_needed(false);
                }
            } else if let Some(signal) = PropertiesChanged::from_message(message.clone()) {
                if fprintd.is_none() || sender != fprintd {
                    continue; // not from fprintd
                }
                let Ok(args) = signal.args() else { continue };
                let Some(value) = args.changed_properties.get(NEEDED) else {
                    continue;
                };
                let header = message.header();
                let Some(path) = header.path() else { continue };
                if ours.as_deref() != Some(path.as_str()) {
                    if !self.is_ours(path.as_str()) {
                        continue;
                    }
                    ours = Some(path.to_string());
                }
                watcher.set_needed(*value == Value::Bool(true));
            }
        }
    }

    fn is_ours(&self, path: &str) -> bool {
        self.property(path, "name")
            .is_ok_and(|v| *v == Value::from(VIRTUAL_DEVICE))
    }

    fn property(&self, path: &str, name: &str) -> Result<OwnedValue> {
        self.call(path, PROPERTIES, "Get", &(DEVICE, name))
    }

    fn call<B, R>(&self, path: &str, interface: &str, method: &str, body: &B) -> Result<R>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        // Without this flag, asking would start fprintd each time it has ended.
        let proxy = zbus::blocking::Proxy::new(&self.connection, FPRINTD, path, interface)?;
        proxy
            .call_with_flags(method, zbus::proxy::MethodFlags::NoAutoStart.into(), body)?
            .ok_or(Error::DBus)
    }
}

/// What we can tell the virtual device.
pub enum Report<'a> {
    Finger(&'a str),
    /// "Please touch again": the picture was too weak.
    TouchAgain,
}

/// Sends one report. Anyone who can write to this socket can claim a touch, so its folder must be
/// readable by root only.
pub fn report(socket: &Path, report: Report) -> Result<()> {
    let text = match report {
        Report::Finger(id) => format!("SCAN {id}"),
        Report::TouchAgain => "RETRY 0".to_owned(),
    };
    UnixStream::connect(socket)
        .and_then(|mut s| s.write_all(text.as_bytes()))
        .map_err(|e| Error::File("sending to fprintd", e.kind()))
}
