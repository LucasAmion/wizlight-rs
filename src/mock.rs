//! An in-process UDP bulb emulator (feature `test-util`).
//!
//! Speaks the real WiZ protocol on an ephemeral port so integration tests can
//! run on any machine, on all three CI platforms, with no hardware and no fixed
//! ports:
//!
//! ```
//! # #[tokio::main]
//! # async fn main() -> Result<(), wizlight::Error> {
//! use wizlight::Bulb;
//! use wizlight::mock::{MockBulb, Personality};
//!
//! let mock = MockBulb::builder()
//!     .personality(Personality::rgb())
//!     .mac("9877d5230f0a")
//!     .start()
//!     .await;
//!
//! let bulb = Bulb::connect_to(mock.addr()).await?;
//! let sys = bulb.get_system_config().await?;
//! assert_eq!(sys.module_name.as_deref(), Some("ESP25_SHRGB_01"));
//! # Ok(())
//! # }
//! ```
//!
//! # Fidelity
//!
//! Behaviour marked *measured* was recorded from an `ESP25_SHRGB_01` on firmware
//! 1.38.0; the quirks are deliberate, because code written against a
//! better-behaved fake would break on real hardware:
//!
//! - Setting colour, temperature or a scene turns the bulb **on**, even if it
//!   was off, and `setState` behaves exactly like `setPilot` in this. Setting
//!   only `dimming` does not — an off bulb ignores it completely.
//! - An out-of-range `dimming` is **truncated to its low byte and clamped**
//!   into `1..=100`, still reporting `success`: `0`, `256`, `512` and `-256`
//!   read back as `1`; `300` as `44`; `1000`, `65535` and `-1` as `100`.
//!   `temp` outside the wire's 1000–12000, a `speed` outside 10–200, a `ratio`
//!   outside 0–100, or a `sceneId` outside 1–248 (and unpopulated `256..=265`)
//!   is rejected with `-32602`. The bulb cannot be trusted to validate.
//! - On a single-head bulb (`ESP25_SHRGB_01`), `ratio` in `0..=100` is
//!   **accepted and silently discarded** — the reply is `success` and `ratio`
//!   never appears in `getPilot`. By contrast, `devices` on a write accepts
//!   only `1` and `3` and refuses `0`, `2` and `4` with `-32602`.
//! - `getPilot` takes a **zero-based** `devices` head index (`0` on a
//!   single-head bulb; `1`, `2`, `3` are refused with `-32602`) and tags the
//!   reply **one-based** (`"devices": 1`).
//! - The accepted `sceneId` range is **wider than the scenes that exist**: all
//!   of 1–248 is taken, including the ~200 ids naming nothing, so a `success`
//!   is no evidence a scene ran. `1000` (Rhythm) and empty `256..=265` custom
//!   slots are refused, which is the opposite of what `pywizlight` documents.
//! - `getPilot` carries `speed` only for paced scenes (`1..=5`, `7`, `8`,
//!   `20..=28`, `30..=33`, `36`, and populated `256..=265`) and `dimming` for
//!   all scenes except Wake up (`9`), Night light (`14`) and Alarm (`35`).
//!   Sending `speed` or `dimming` where the active mode does not use it —
//!   whether in the scene-activation packet or as a bare follow-up write over
//!   a static scene, an undimmable scene, or `sceneId: 0` (colour/temp) — is
//!   accepted and silently discarded.
//! - A `temp` *inside* that wire range but outside the model's own `cctRange`
//!   is accepted, **clamped into the reported range, and read back clamped**:
//!   a bulb reporting 2200–6500 answers `success` to 12000 and then reports
//!   6500. Acceptance is not the same as being honoured, which is why the
//!   usable range comes from `getModelConfig`.
//! - Colour, colour temperature and scene are mutually exclusive: setting one
//!   clears the others (including dropping `speed` when leaving a paced scene
//!   for colour or temperature).
//! - `r`/`g`/`b`/`c`/`w` are **one instruction, not five fields**. A write
//!   replaces all five, so the channels it leaves out go dark; and the group
//!   counts only if something in it is non-zero. An all-zero group is
//!   discarded whole — the bulb keeps showing what it was showing and does not
//!   even come on — which is why `{"w":0}` draws `-32600` (nothing is left in
//!   the request) while `{"state":true,"w":0}` succeeds and quietly does
//!   nothing to the emitters.
//! - Every channel (`r`, `g`, `b`, `c`, `w`) is **truncated to its low byte**
//!   rather than range-checked: `300` reads back as `44`, `-1` as `255`. This
//!   is also all there is to `256` being refused — it truncates to `0`, and
//!   the rule above does the rest.
//! - A `syncPilot` push can be emitted *before* the reply to the request that
//!   caused it. Off by default; see [`MockBulb::push_before_ack`].
//! - A `setPilot` with **no `params` key** is `-32602`, while one with an
//!   **empty `params` object** or an **unknown parameter key** (such as
//!   `{"nonsense":1}`) is `-32600` — a different code for what looks like the
//!   same mistake.
//! - `reboot` and `reset` are both **refused** with `-32600 Invalid Request`
//!   in every spelling of `params` (absent, `{}`, `null`), and the bulb
//!   carries on answering without rebooting or unpairing. Note the code:
//!   `-32601 Method not found` would mean the firmware lacked the method, and
//!   it does not. `pywizlight` sends both and ignores the reply, which is why
//!   nobody noticed.
//! - Garbage that is not JSON draws `-32700`, in a reply with no `method`.
//! - `getPower` is **not socket-only**: the RGB personality answers it, always
//!   with `0`, whatever the bulb is doing.
//! - `pulse` requires both `delta` and `duration` (omitting either, or sending
//!   an empty `params` object, draws `-32602`). `delta` is truncated to 16 bits
//!   and `0` (`±65536`, `±131072`, …) is refused with `-32602`; `duration: 0`
//!   is likewise refused with `-32602`. While a pulse is running, `getPilot`
//!   reports `"sceneId": 248` and `"effect": "pulse"` without turning an off
//!   bulb on, and restores the prior state when the pulse finishes (unless
//!   cancelled by an intervening `setPilot` / `setState`). No `"src": "udp"`
//!   `syncPilot` push is emitted by `pulse`.
//!
//! # Unmodelled (not covered by `docs/captures/`)
//!
//! Anything the hardware captures do not cover is left unmodelled and listed
//! here so the boundary between measured truth and test scaffolding is explicit:
//!
//! - Dual-head (`ESP20_DHRGB_01`) behaviour: no dual-head unit is on hand, so
//!   accepting `devices: 2` on write, `devices: 1` on `getPilot`, and retaining
//!   `ratio` / `devices` in `Personality::dual_head()` is assumed from
//!   `pywizlight` rather than measured.
//! - Fan parameters and the six non-`ESP25_SHRGB_01` config fixtures
//!   (`ESP01_SHRGB_03`, `ESP14_SHTW1C_01`, `ESP06_SHDW9_01`, `ESP10_SOCKET_06`,
//!   `ESP03_FANDIMS_31`, `1.8.0`, `ESP20_DHRGB_01`), which are lifted from
//!   `pywizlight`'s recorded device dumps.
//!
//! The bulb binds `0.0.0.0`, not `127.0.0.1`: a loopback-bound socket never
//! receives broadcast, which discovery tests depend on.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// The port real bulbs push `syncPilot` updates to.
pub const PUSH_PORT: u16 = crate::PUSH_PORT;
/// The port real bulbs listen on.
pub const BULB_PORT: u16 = crate::PORT;

/// A model of bulb, with the config responses that model actually returns.
///
/// The RGB personality is our own capture; the others are lifted from
/// `pywizlight`'s recorded device dumps, so the harness can play hardware we do
/// not own.
#[derive(Clone, Copy, Debug)]
pub struct Personality {
    /// `moduleName` as reported by `getSystemConfig`, or empty on firmware too
    /// old to report one.
    pub module_name: &'static str,
    /// Firmware version as reported by `getSystemConfig`.
    pub fw_version: &'static str,
    system_config: &'static str,
    model_config: &'static str,
    user_config: &'static str,
    power: Option<&'static str>,
}

const METHOD_NOT_FOUND: &str =
    r#"{"env":"pro","error":{"code":-32601,"message":"Method not found"}}"#;

impl Personality {
    /// `ESP25_SHRGB_01` on firmware 1.38.0 — the hardware everything else was
    /// measured against. Full colour, 2200–6500 K.
    pub fn rgb() -> Self {
        Self {
            module_name: "ESP25_SHRGB_01",
            fw_version: "1.38.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"9877d5230f0a","homeId":19328771,"roomId":32205219,"rgn":"eu","moduleName":"ESP25_SHRGB_01","fwVersion":"1.38.0","groupId":0,"ping":0,"accUdpPropRate":100,"rdIdUidHash":"5f92d6b617a4c3c9e32c744f3e1cd51cbaf5c82c40213fde387838d5014dcdc3"}}"#,
            model_config: r#"{"method":"getModelConfig","env":"pro","result":{"devTotal":1,"headTotal":1,"swHead":0,"ps":3,"hasGradient":1,"nightLightOff":0,"wifiMaxTxPower":18,"minDimLevel":10,"devices":1,"devType":0,"lightType":1,"pwmFreq":1000,"pwmRes":13,"pwmRange":[0,100],"pwmRanges":[0,1000,0,1000,0,1000,0,1000,0,1000],"wcr":80,"nowc":1,"cctRange":[2200,2700,6500,6500],"renderFactor":[255,110,140,255,0,0,40,110,140,240],"wizc1":{"mode":[0,0,0,0,0,0,0]},"wizc2":{"mode":[0,0,0,0,0,0,0]},"drvIface":4,"i2cDrv":[{"chip":"BP5768D","addr":255,"freq":200,"curr":[10,8,6,23,22],"output":[2,1,3,4,5]}],"hasCctTable":16}}"#,
            user_config: r#"{"method":"getUserConfig","env":"pro","result":{"fadeIn":500,"fadeOut":500,"dftDim":100,"opMode":0,"po":false,"minDimming":0,"tapSensor":1,"autoUpd":1,"devices":1,"dim2WarmPoints":[[1800,1],[1800,10],[2700,50],[4200,90],[4200,100]],"wizc1":{"mode":[11,0,0,0,0,0,0],"opts":{"dim":100}},"wizc2":{"mode":[0,255,0,0,0,0,0],"opts":{"dim":100}},"apStkEn":false,"confTs":2}}"#,
            // Measured: this model implements getPower and its meter does not.
            // Zero at full brightness, zero dimmed, zero switched off — so the
            // method answering says nothing about the number being usable.
            power: Some(r#"{"method":"getPower","env":"pro","result":{"power":0}}"#),
        }
    }

    /// `ESP01_SHRGB_03` on 1.25.0 — an older RGB bulb whose `getModelConfig`
    /// carries none of the fields the 1.38.0 firmware added.
    pub fn rgb_legacy() -> Self {
        Self {
            module_name: "ESP01_SHRGB_03",
            fw_version: "1.25.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"a8bb5006033d","homeId":653906,"roomId":989983,"moduleName":"ESP01_SHRGB_03","fwVersion":"1.25.0","groupId":0,"drvConf":[30,1],"ewf":[255,0,255,255,0,0,0],"ewfHex":"ff00ffff000000","ping":0}}"#,
            model_config: r#"{"method":"getModelConfig","env":"pro","result":{"ps":1,"pwmFreq":1000,"pwmRange":[3,100],"wcr":30,"nowc":1,"cctRange":[2200,2700,4800,6500],"renderFactor":[171,255,75,255,43,85,0,0,0,0]}}"#,
            user_config: METHOD_NOT_FOUND,
            power: None,
        }
    }

    /// `ESP14_SHTW1C_01` on 1.18.0 — tunable white. No `getModelConfig` at all,
    /// so the Kelvin range has to come from `getUserConfig`.
    pub fn tunable_white() -> Self {
        Self {
            module_name: "ESP14_SHTW1C_01",
            fw_version: "1.18.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"a8bb503ea5f4","homeId":5385975,"roomId":0,"homeLock":false,"pairingLock":false,"typeId":0,"moduleName":"ESP14_SHTW1C_01","fwVersion":"1.18.0","groupId":0,"drvConf":[20,1]}}"#,
            model_config: METHOD_NOT_FOUND,
            user_config: r#"{"method":"getUserConfig","env":"pro","result":{"fadeIn":450,"fadeOut":500,"fadeNight":false,"dftDim":100,"pwmRange":[0,100],"whiteRange":[2700,6500],"extRange":[2700,6500],"opMode":0,"po":false}}"#,
            power: None,
        }
    }

    /// `ESP06_SHDW9_01` on 1.11.7 — dimmable white only.
    pub fn dimmable_white() -> Self {
        Self {
            module_name: "ESP06_SHDW9_01",
            fw_version: "1.11.7",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"a8bb509f71d1","homeId":0,"homeLock":false,"pairingLock":false,"typeId":0,"moduleName":"ESP06_SHDW9_01","fwVersion":"1.11.7","groupId":0,"drvConf":[20,1]}}"#,
            model_config: METHOD_NOT_FOUND,
            user_config: r#"{"method":"getUserConfig","env":"pro","result":{"fadeIn":450,"fadeOut":500,"fadeNight":false,"dftDim":100,"pwmRange":[0,100],"whiteRange":[2700,6500],"extRange":[2700,6500]}}"#,
            power: None,
        }
    }

    /// `ESP10_SOCKET_06` on 1.25.0 — a smart plug: on/off, no colour.
    pub fn socket() -> Self {
        Self {
            module_name: "ESP10_SOCKET_06",
            fw_version: "1.25.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"a8bb5006033d","homeId":653906,"roomId":989983,"moduleName":"ESP10_SOCKET_06","fwVersion":"1.25.0","groupId":0,"drvConf":[20,2],"ewf":[255,0,255,255,0,0,0],"ewfHex":"ff00ffff000000","ping":0}}"#,
            model_config: r#"{"method":"getModelConfig","env":"pro","result":{"ps":1,"pwmFreq":200,"pwmRange":[1,100],"wcr":20,"nowc":2,"cctRange":[2700,2700,2700,2700],"renderFactor":[255,0,255,255,0,0,0,0,0,0]}}"#,
            user_config: METHOD_NOT_FOUND,
            power: Some(r#"{"method":"getPower","env":"pro","result":{"power":1065385}}"#),
        }
    }

    /// Replaces the `getSystemConfig` reply.
    ///
    /// For the answers no real model gives — a bulb that reports neither a
    /// `moduleName` nor a `typeId`, or a module name with no identifier in it.
    /// Both come from `pywizlight`'s synthetic fixtures rather than from any
    /// device, so they are supplied at the call site instead of pretending to
    /// be a model.
    #[must_use]
    pub fn with_system_config(mut self, system_config: &'static str) -> Self {
        self.system_config = system_config;
        self
    }

    /// Replaces the `getModelConfig` reply, for the same reason.
    #[must_use]
    pub fn with_model_config(mut self, model_config: &'static str) -> Self {
        self.model_config = model_config;
        self
    }

    /// `ESP03_FANDIMS_31` on 1.31.32 — a ceiling fan with a dimmable white
    /// light, and the only personality whose `getModelConfig` reports a
    /// `fanSpeed`.
    pub fn fan() -> Self {
        Self {
            module_name: "ESP03_FANDIMS_31",
            fw_version: "1.31.32",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"d8a0119906b7","homeId":5385975,"roomId":8016844,"rgn":"eu","moduleName":"ESP03_FANDIMS_31","fwVersion":"1.31.32","groupId":0,"ping":0}}"#,
            model_config: r#"{"method":"getModelConfig","env":"pro","result":{"ps":1,"pwmFreq":200,"pwmRange":[0,100],"wcr":20,"nowc":1,"cctRange":[2700,2700,2700,2700],"renderFactor":[255,0,255,255,0,0,0,0,0,0],"fanSpeed":6,"wizc1":{"mode":[0,0,0,0,0,0,0]},"wizc2":{"mode":[0,0,0,0,0,0,0]}}}"#,
            user_config: METHOD_NOT_FOUND,
            power: None,
        }
    }

    /// A dimmable white bulb on firmware 1.8.0, which is too old to report a
    /// `moduleName` at all: the class has to come from its `typeId`, and the
    /// white channel count from `drvConf`.
    pub fn firmware_1_8_0() -> Self {
        Self {
            module_name: "",
            fw_version: "1.8.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"a8bb502054e3","homeId":5385975,"homeLock":false,"pairingLock":false,"typeId":0,"fwVersion":"1.8.0","groupId":0,"drvConf":[20,1]}}"#,
            model_config: METHOD_NOT_FOUND,
            user_config: r#"{"method":"getUserConfig","env":"pro","result":{"fadeIn":500,"fadeOut":500,"fadeNight":false,"dftDim":100,"pwmRange":[5,100],"whiteRange":[2700,2700]}}"#,
            power: None,
        }
    }

    /// `ESP20_DHRGB_01` on 1.35.0 — dual head, so `devices` matters.
    pub fn dual_head() -> Self {
        Self {
            module_name: "ESP20_DHRGB_01",
            fw_version: "1.35.0",
            system_config: r#"{"method":"getSystemConfig","env":"pro","result":{"mac":"444f8ec47828","homeId":653906,"roomId":989983,"moduleName":"ESP20_DHRGB_01","fwVersion":"1.35.0","groupId":0,"drvConf":[30,1],"ewf":[255,0,255,255,0,0,0],"ewfHex":"ff00ffff000000","ping":0}}"#,
            model_config: r#"{"method":"getModelConfig","env":"pro","result":{"ps":1,"pwmFreq":2000,"pwmRange":[1,100],"wcr":20,"nowc":2,"cctRange":[2200,2700,6500,6500],"renderFactor":[255,255,170,255,0,0,42,200,255,255]}}"#,
            user_config: METHOD_NOT_FOUND,
            power: None,
        }
    }
}

/// Builds a [`MockBulb`].
#[derive(Debug)]
pub struct MockBulbBuilder {
    personality: Personality,
    mac: String,
    port: u16,
    push_port: u16,
    pilot: Option<Value>,
    custom_modes: u8,
}

impl MockBulbBuilder {
    /// Chooses the model this bulb pretends to be.
    #[must_use]
    pub fn personality(mut self, personality: Personality) -> Self {
        self.personality = personality;
        self
    }

    /// Overrides the MAC, which is how discovery de-duplicates bulbs.
    #[must_use]
    pub fn mac(mut self, mac: &str) -> Self {
        self.mac = mac.to_owned();
        self
    }

    /// Binds a fixed port instead of an ephemeral one. Only worth doing for
    /// discovery tests, which need the real 38899.
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Sends push updates somewhere other than the real 38900, so push tests
    /// can bind an ephemeral port and run in parallel.
    #[must_use]
    pub fn push_port(mut self, port: u16) -> Self {
        self.push_port = port;
        self
    }

    /// Replaces the initial `getPilot` state.
    #[must_use]
    pub fn pilot(mut self, pilot: Value) -> Self {
        self.pilot = Some(pilot);
        self
    }

    /// Saves `count` custom light modes into the user slots, `256` upwards.
    ///
    /// Measured: a slot refuses a write until a custom mode has been *saved*
    /// into it from the WiZ app — playing it is not required — and the slots
    /// fill in order. A bulb whose owner has never made one refuses all ten,
    /// which is the default here.
    #[must_use]
    pub fn custom_modes(mut self, count: u8) -> Self {
        self.custom_modes = count;
        self
    }

    /// Binds the socket and starts serving.
    pub async fn start(self) -> MockBulb {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, self.port))
            .await
            .expect("bind mock bulb");
        let port = socket.local_addr().expect("local_addr").port();
        let socket = Arc::new(socket);

        let pilot = self.pilot.unwrap_or_else(|| {
            json!({
                "mac": self.mac,
                "rssi": -55,
                "state": true,
                "sceneId": 11,
                "temp": 2700,
                "dimming": 100,
            })
        });

        let model_config = config(self.personality.model_config, &self.mac);
        let user_config = config(self.personality.user_config, &self.mac);
        let shared = Arc::new(Shared {
            mac: self.mac.clone(),
            system_config: config(self.personality.system_config, &self.mac),
            kelvin_range: reported_kelvin_range(&model_config, &user_config),
            custom_modes: self.custom_modes,
            dual_head: self.personality.module_name.contains("_DH"),
            model_config,
            user_config,
            power: self.personality.power.map(|p| config(p, &self.mac)),
            state: Mutex::new(State {
                pilot: pilot.as_object().expect("pilot is an object").clone(),
                push_port: self.push_port,
                ..State::default()
            }),
        });

        let task = tokio::spawn(serve(Arc::clone(&socket), Arc::clone(&shared)));

        MockBulb {
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            mac: self.mac,
            shared,
            task,
        }
    }
}

/// A fake bulb listening on UDP.
///
/// Dropping it stops the server.
pub struct MockBulb {
    addr: SocketAddr,
    mac: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for MockBulb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockBulb")
            .field("addr", &self.addr)
            .field("mac", &self.mac)
            .finish_non_exhaustive()
    }
}

impl MockBulb {
    /// Starts a full-colour bulb on an ephemeral port.
    pub async fn start() -> Self {
        Self::builder().start().await
    }

    /// Starts configuring a bulb.
    pub fn builder() -> MockBulbBuilder {
        MockBulbBuilder {
            personality: Personality::rgb(),
            mac: "9877d5230f0a".to_owned(),
            port: 0,
            push_port: PUSH_PORT,
            pilot: None,
            custom_modes: 0,
        }
    }

    /// Where to send requests. Always loopback, whatever the socket is bound to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The port the bulb is listening on.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The bulb's MAC.
    pub fn mac(&self) -> &str {
        &self.mac
    }

    /// Every datagram received, in order, exactly as it arrived on the wire.
    pub fn requests(&self) -> Vec<String> {
        self.shared.state.lock().unwrap().requests.clone()
    }

    /// The most recent datagram, parsed.
    pub fn last_request(&self) -> Option<Value> {
        self.requests()
            .last()
            .and_then(|raw| serde_json::from_str(raw).ok())
    }

    /// The bulb's current state, as `getPilot` would report it.
    pub fn pilot(&self) -> Value {
        Value::Object(self.shared.state.lock().unwrap().pilot.clone())
    }

    /// Silently discards the next `n` datagrams, for exercising retries and
    /// timeouts.
    pub fn drop_next(&self, n: usize) {
        self.shared.state.lock().unwrap().drop_next = n;
    }

    /// Answers the next `n` requests with something that is not JSON.
    pub fn malformed_next(&self, n: usize) {
        self.shared.state.lock().unwrap().malformed_next = n;
    }

    /// Answers the next `n` requests with this error instead of a result.
    pub fn error_next(&self, n: usize, code: i64, message: &str) {
        let mut state = self.shared.state.lock().unwrap();
        state.error_next = n;
        state.error = (code, message.to_owned());
    }

    /// Delays every reply, for exercising timeouts and slow-bulb behaviour.
    pub fn set_latency(&self, latency: Option<Duration>) {
        self.shared.state.lock().unwrap().latency = latency;
    }

    /// Emits the `syncPilot` push *before* the reply to the request that caused
    /// it — an ordering real hardware does produce.
    pub fn push_before_ack(&self, yes: bool) {
        self.shared.state.lock().unwrap().push_first = yes;
    }

    /// Redirects pushes to another port after the bulb has started, for tests
    /// that only learn the client's port once it exists. Takes effect at the
    /// next registration.
    pub fn set_push_port(&self, port: u16) {
        self.shared.state.lock().unwrap().push_port = port;
    }

    /// Whether a client has registered for push updates, and where they go.
    pub fn push_target(&self) -> Option<SocketAddr> {
        self.shared.state.lock().unwrap().push_target
    }

    /// Sends an unsolicited heartbeat push, as a real bulb does periodically.
    /// Returns `false` if nobody has registered.
    pub async fn push_heartbeat(&self) -> bool {
        let Some(target) = self.push_target() else {
            return false;
        };
        let msg = self.shared.sync_pilot("hb");
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .await
            .expect("bind push socket");
        socket
            .send_to(msg.to_string().as_bytes(), target)
            .await
            .expect("send heartbeat");
        true
    }
}

impl Drop for MockBulb {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn config(raw: &str, mac: &str) -> Value {
    let mut value: Value = serde_json::from_str(raw).expect("fixture is valid JSON");
    if let Some(result) = value.get_mut("result").and_then(Value::as_object_mut) {
        if result.contains_key("mac") {
            result.insert("mac".into(), json!(mac));
        }
    }
    value
}

/// The Kelvin range a personality reports, as `setPilot` needs it: the outer
/// bounds of `cctRange`, or of the older `extRange` / `whiteRange`.
fn reported_kelvin_range(model_config: &Value, user_config: &Value) -> Option<(i64, i64)> {
    let bounds = |config: &Value, key: &str| -> Option<(i64, i64)> {
        let values: Vec<i64> = config
            .get("result")?
            .get(key)?
            .as_array()?
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        Some((*values.iter().min()?, *values.iter().max()?))
    };
    bounds(model_config, "cctRange")
        .or_else(|| bounds(user_config, "extRange"))
        .or_else(|| bounds(user_config, "whiteRange"))
}

struct Shared {
    mac: String,
    system_config: Value,
    model_config: Value,
    user_config: Value,
    power: Option<Value>,
    /// What `temp` is clamped into; `None` for a personality that reports no
    /// range at all, which is then left to store whatever it was sent.
    kelvin_range: Option<(i64, i64)>,
    /// How many of the ten user slots hold a custom light mode. Measured: a
    /// slot only accepts a write once one has been *saved* into it from the
    /// app, and slots fill in order, so this is a count rather than a set.
    custom_modes: u8,
    /// Whether the personality has two light heads (`_DH` in `moduleName`).
    dual_head: bool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pilot: Map<String, Value>,
    pre_pulse_pilot: Option<Map<String, Value>>,
    pulse_epoch: u64,
    requests: Vec<String>,
    push_target: Option<SocketAddr>,
    push_port: u16,
    drop_next: usize,
    malformed_next: usize,
    error_next: usize,
    error: (i64, String),
    latency: Option<Duration>,
    push_first: bool,
}

/// What the bulb decided to do about one datagram.
#[derive(Default)]
struct Reaction {
    latency: Option<Duration>,
    reply: Option<Vec<u8>>,
    push: Option<(SocketAddr, Vec<u8>)>,
    push_first: bool,
    pulse_timer: Option<(u64, Duration)>,
}

async fn serve(socket: Arc<UdpSocket>, shared: Arc<Shared>) {
    let mut buf = vec![0u8; 4096];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf).await else {
            continue;
        };
        let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
        let reaction = shared.react(&raw, from);
        if let Some((epoch, hold)) = reaction.pulse_timer {
            let shared_timer = Arc::clone(&shared);
            tokio::spawn(async move {
                tokio::time::sleep(hold).await;
                let mut state = shared_timer.state.lock().unwrap();
                if state.pulse_epoch == epoch {
                    if let Some(previous) = state.pre_pulse_pilot.take() {
                        state.pilot = previous;
                    }
                }
            });
        }
        let socket = Arc::clone(&socket);
        tokio::spawn(async move {
            if let Some(latency) = reaction.latency {
                tokio::time::sleep(latency).await;
            }
            let ack = async {
                if let Some(reply) = &reaction.reply {
                    let _ = socket.send_to(reply, from).await;
                }
            };
            let push = async {
                if let Some((target, msg)) = &reaction.push {
                    let _ = socket.send_to(msg, *target).await;
                }
            };
            if reaction.push_first {
                push.await;
                ack.await;
            } else {
                ack.await;
                push.await;
            }
        });
    }
}

impl Shared {
    fn react(&self, raw: &str, from: SocketAddr) -> Reaction {
        let mut state = self.state.lock().unwrap();
        state.requests.push(raw.to_owned());

        if state.drop_next > 0 {
            state.drop_next -= 1;
            return Reaction::default();
        }
        let latency = state.latency;
        if state.malformed_next > 0 {
            state.malformed_next -= 1;
            return Reaction {
                latency,
                reply: Some(b"garbage".to_vec()),
                ..Reaction::default()
            };
        }

        let Ok(request) = serde_json::from_str::<Value>(raw) else {
            return reply(latency, parse_error());
        };
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            return reply(latency, parse_error());
        };

        if state.error_next > 0 {
            state.error_next -= 1;
            let (code, message) = state.error.clone();
            return reply(latency, error(method, code, &message));
        }

        match method {
            "getPilot" => match read_pilot(&state.pilot, request.get("params"), self.dual_head) {
                Ok(result) => reply(
                    latency,
                    json!({"method": "getPilot", "env": "pro", "result": result}),
                ),
                Err((code, message)) => reply(latency, error(method, code, &message)),
            },
            "getSystemConfig" => reply(latency, self.system_config.clone()),
            "getModelConfig" => reply(latency, self.model_config.clone()),
            "getUserConfig" => reply(latency, self.user_config.clone()),
            "getPower" => match &self.power {
                Some(power) => reply(latency, power.clone()),
                None => reply(latency, error(method, -32601, "Method not found")),
            },
            "registration" => {
                let params = request.get("params").cloned().unwrap_or(Value::Null);
                let register = params
                    .get("register")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if register {
                    let ip = params
                        .get("phoneIp")
                        .and_then(Value::as_str)
                        .and_then(|ip| ip.parse::<IpAddr>().ok())
                        .unwrap_or_else(|| from.ip());
                    let push_port = state.push_port;
                    state.push_target = Some(SocketAddr::new(ip, push_port));
                } else {
                    state.push_target = None;
                }
                let ack = json!({
                    "method": "registration",
                    "env": "pro",
                    "result": {"mac": self.mac, "success": true},
                });
                let push = register.then(|| self.push_from(&state, "wizc1"));
                Reaction {
                    latency,
                    reply: Some(ack.to_string().into_bytes()),
                    push: push.flatten(),
                    push_first: state.push_first,
                    pulse_timer: None,
                }
            }
            // Measured: both `reboot` and `reset` are refused with -32600 in
            // every params shape, and the bulb neither reboots nor unpairs.
            // See the fidelity notes at the top of the module.
            "reboot" | "reset" => reply(latency, error(method, -32600, "Invalid Request")),
            "setPilot" | "setState" => {
                match apply(
                    &mut state.pilot,
                    request.get("params"),
                    self.kelvin_range,
                    self.custom_modes,
                    self.dual_head,
                ) {
                    Err((code, message)) => reply(latency, error(method, code, &message)),
                    Ok(()) => {
                        state.pre_pulse_pilot = None;
                        state.pulse_epoch = state.pulse_epoch.wrapping_add(1);
                        state.pilot.remove("effect");
                        let ack = json!({
                            "method": method,
                            "env": "pro",
                            "result": {"success": true},
                        });
                        Reaction {
                            latency,
                            reply: Some(ack.to_string().into_bytes()),
                            push: self.push_from(&state, "udp"),
                            push_first: state.push_first,
                            pulse_timer: None,
                        }
                    }
                }
            }
            "pulse" => match apply_pulse(&mut state, request.get("params")) {
                Err((code, message)) => reply(latency, error(method, code, &message)),
                Ok(hold) => {
                    let ack = json!({
                        "method": "pulse",
                        "env": "pro",
                        "result": {"success": true},
                    });
                    Reaction {
                        latency,
                        reply: Some(ack.to_string().into_bytes()),
                        push: None,
                        push_first: state.push_first,
                        pulse_timer: Some((state.pulse_epoch, hold)),
                    }
                }
            },
            other => reply(latency, error(other, -32601, "Method not found")),
        }
    }

    fn push_from(&self, state: &State, src: &str) -> Option<(SocketAddr, Vec<u8>)> {
        let target = state.push_target?;
        let mut params = state.pilot.clone();
        params.insert("devices".into(), json!(1));
        params.insert("src".into(), json!(src));
        if src == "hb" {
            params.insert("mqttCd".into(), json!(0));
            params.insert("ts".into(), json!(unix_now()));
        }
        let msg = json!({"method": "syncPilot", "env": "pro", "params": params});
        Some((target, msg.to_string().into_bytes()))
    }

    fn sync_pilot(&self, src: &str) -> Value {
        let state = self.state.lock().unwrap();
        let mut params = state.pilot.clone();
        params.insert("devices".into(), json!(1));
        params.insert("src".into(), json!(src));
        if src == "hb" {
            params.insert("mqttCd".into(), json!(0));
            params.insert("ts".into(), json!(unix_now()));
        }
        json!({"method": "syncPilot", "env": "pro", "params": params})
    }
}

/// Validates optional `getPilot` params and builds the response payload.
///
/// Measured on `ESP25_SHRGB_01` fw 1.38.0: `getPilot` works with no `params`
/// key or with `{}`. When `devices` is supplied on a read, it is a
/// **zero-based** head index (`0` accepted on a single-head bulb, `1`/`2`/`3`
/// refused with `-32602`) and the reply tags the head **one-based**
/// (`"devices": 1`).
fn read_pilot(
    pilot: &Map<String, Value>,
    params: Option<&Value>,
    dual_head: bool,
) -> Result<Value, (i64, String)> {
    let invalid = || (-32602, "Invalid params".to_owned());
    let mut result = pilot.clone();
    let Some(params) = params else {
        return Ok(Value::Object(result));
    };
    let params = params.as_object().ok_or_else(invalid)?;
    if let Some(devices) = params.get("devices") {
        let head = devices.as_i64().ok_or_else(invalid)?;
        let max_head = i64::from(dual_head);
        if !(0..=max_head).contains(&head) {
            return Err(invalid());
        }
        result.insert("devices".into(), json!(head + 1));
    }
    Ok(Value::Object(result))
}

/// Applies `setPilot` params to the current state, or explains why the bulb
/// refused.
///
/// `kelvin_range` is the model's own reported range, which is what a `temp`
/// gets clamped into — a different bound from the one the wire accepts.
/// `custom_modes` is how many user slots hold a saved custom light mode.
fn apply(
    pilot: &mut Map<String, Value>,
    params: Option<&Value>,
    kelvin_range: Option<(i64, i64)>,
    custom_modes: u8,
    dual_head: bool,
) -> Result<(), (i64, String)> {
    let invalid = || (-32602, "Invalid params".to_owned());
    let invalid_request = || (-32600, "Invalid Request".to_owned());
    let params = params.and_then(Value::as_object).ok_or_else(invalid)?;
    // Measured: an absent `params` key and an empty one are not the same
    // request. `{"method":"setPilot"}` is invalid *params*; adding `"params":{}`
    // makes it an invalid *request*.
    if params.is_empty() {
        return Err(invalid_request());
    }

    // Validate everything before touching the state: a rejected request must
    // leave the bulb exactly as it was.
    for (key, value) in params {
        match key.as_str() {
            "state" => {
                value.as_bool().ok_or_else(invalid)?;
            }
            // Measured: the wire has no range check here at all. Anything
            // outside a byte is truncated to its low eight bits and accepted —
            // 300 reads back as 44, 1000 as 232, 65535 and -1 as 255. Which is
            // also the whole explanation for 256 being refused: it truncates
            // to 0, and an all-zero channel group is discarded, leaving a
            // request with nothing in it. See the group rule below.
            "r" | "g" | "b" | "c" | "w" => {
                value.as_i64().ok_or_else(invalid)?;
            }
            // Measured: 0 and 101..=255 come back as success and are clamped
            // into 1..=100.
            "dimming" => {
                value.as_i64().ok_or_else(invalid)?;
            }
            // Measured: the wire bound is 1000-12000, and 999 or 15000 are
            // refused. Anything inside it is accepted whatever the model's own
            // range says, and clamped into it below.
            "temp" => {
                let v = value.as_i64().ok_or_else(invalid)?;
                if !(1000..=12_000).contains(&v) {
                    return Err(invalid());
                }
            }
            // Measured: 1-248 is accepted, but only 1-41 does anything — the
            // rest clamps onto 41, which `shape_scene` below imitates. `0` is
            // refused on a write while being reported on a read. A user slot in
            // 256-265 is accepted only while it holds a custom mode saved in
            // the app, which is why an empty harness refuses all ten.
            "sceneId" => {
                let v = value.as_i64().ok_or_else(invalid)?;
                let slot = v.checked_sub(255).unwrap_or(0);
                let populated = (1..=i64::from(custom_modes)).contains(&slot);
                if !(1..=248).contains(&v) && !populated {
                    return Err(invalid());
                }
            }
            // Measured: 9 and 201 are refused, 10 and 200 accepted. Unlike
            // `dimming`, the bulb enforces this one. Whether it also refuses a
            // `speed` with no animating scene behind it (`sceneId: 0`) was not
            // tested, so nothing here pretends to know.
            "speed" => {
                let v = value.as_i64().ok_or_else(invalid)?;
                if !(10..=200).contains(&v) {
                    return Err(invalid());
                }
            }
            // Measured: 0..=100 is accepted and 101 is refused with -32602. On
            // a single-head bulb, an accepted `ratio` is silently discarded and
            // never appears in `getPilot`.
            "ratio" => {
                let v = value.as_i64().ok_or_else(invalid)?;
                if !(0..=100).contains(&v) {
                    return Err(invalid());
                }
            }
            // Measured: on a single-head bulb, 1 and 3 are accepted while 0, 2
            // and 4 are refused with -32602. On a dual-head bulb, 2 is also
            // accepted.
            "devices" => {
                let v = value.as_i64().ok_or_else(invalid)?;
                let valid = if dual_head {
                    (1..=3).contains(&v)
                } else {
                    v == 1 || v == 3
                };
                if !valid {
                    return Err(invalid());
                }
            }
            // Measured: `{"method":"setPilot","params":{"nonsense":1}}` draws
            // `-32600 Invalid Request`.
            _ => return Err(invalid_request()),
        }
    }

    let colour = ["r", "g", "b", "c", "w"];
    // Measured: the five channels are one instruction, honoured only if
    // something in it is lit. An all-zero group is discarded whole — the bulb
    // keeps showing what it was showing, and does not even come on — and a
    // request left with nothing else in it is refused as an empty one. So
    // `{"w":0}` is -32600 while `{"state":true,"w":0}` succeeds, turns the
    // bulb on, and leaves the colour it was already showing alone.
    let sent: Vec<&str> = colour
        .iter()
        .copied()
        .filter(|key| params.contains_key(*key))
        .collect();
    let channels = !sent.is_empty()
        && sent
            .iter()
            .any(|key| byte(params.get(*key).unwrap_or(&Value::Null)) != 0);
    if !sent.is_empty() && !channels && params.len() == sent.len() {
        return Err(invalid_request());
    }

    let lit = pilot.get("state").and_then(Value::as_bool).unwrap_or(false);
    let activating = channels || params.contains_key("temp") || params.contains_key("sceneId");

    // Measured: a bulb that is off ignores anything that does not either name a
    // new state or imply one. `{"dimming":55}` sent to an off bulb reports
    // success and changes nothing at all — not even the stored brightness.
    if !lit && !activating && !params.contains_key("state") {
        return Ok(());
    }
    // Measured: colour, temperature and scene all switch the bulb on.
    if activating {
        pilot.insert("state".into(), json!(true));
    }

    // Measured: a channel write replaces all five, so the ones it leaves out
    // go dark rather than staying as they were. `{"w":128}` on a bulb showing
    // 255,80,0 leaves it showing nothing but the warm white.
    if channels {
        pilot.remove("temp");
        pilot.remove("speed");
        pilot.insert("sceneId".into(), json!(0));
        for key in colour {
            pilot.insert(key.to_string(), json!(0));
        }
    }
    if params.contains_key("temp") {
        for key in colour {
            pilot.remove(key);
        }
        pilot.remove("speed");
        pilot.insert("sceneId".into(), json!(0));
    }
    if let Some(scene) = params.get("sceneId").and_then(Value::as_i64) {
        if scene != 0 {
            for key in colour {
                pilot.remove(key);
            }
            pilot.remove("temp");
        }
    }

    for (key, value) in params {
        // A discarded channel group leaves no trace: not the values, and not
        // the mode switch either.
        if colour.contains(&key.as_str()) && !channels {
            continue;
        }
        // Measured on ESP25_SHRGB_01: a single-head bulb accepts `ratio` (0..=100)
        // and `devices` (1 or 3) on a write and never reports them back in
        // `getPilot`.
        if !dual_head && matches!(key.as_str(), "ratio" | "devices") {
            continue;
        }
        let value = match (key.as_str(), kelvin_range) {
            ("r" | "g" | "b" | "c" | "w", _) => json!(byte(value)),
            // Measured on ESP25_SHRGB_01 fw 1.38.0: dimming is truncated to
            // its low eight bits (`value.rem_euclid(256)`), clamped into
            // 1..=100 (so 0, 256, 512, -256 read back as 1; 300 reads back as
            // 44; 1000, 65535, -1 read back as 100), and reported clamped.
            ("dimming", _) => {
                let raw = value.as_i64().unwrap_or(100).rem_euclid(256);
                json!(raw.clamp(1, 100))
            }
            // Measured on ESP25_SHRGB_01 fw 1.38.0, whose reported cctRange is
            // 2200-6500: `temp` is clamped into that range in both directions
            // and reported back clamped — 1000 reads as 2200, 9000 and 12000
            // read as 6500. So a `success` says nothing about the bulb having
            // honoured the temperature, and the range worth knowing is the one
            // getModelConfig reports rather than the one the wire takes.
            ("temp", Some((min, max))) => json!(value.as_i64().unwrap_or(min).clamp(min, max)),
            _ => value.clone(),
        };
        pilot.insert(key.clone(), value);
    }

    shape_scene(pilot);
    Ok(())
}

/// Applies `pulse` params to the current state, returning the active hold
/// duration (`2 * duration` ms, capped to avoid runaway sleeps in tests).
///
/// Measured on `ESP25_SHRGB_01` fw 1.38.0:
/// - Both `delta` and `duration` are required integers; empty or incomplete
///   `params` draw `-32602 Invalid params`.
/// - `delta` is truncated to 16 bits and `0` (`0`, `±65536`, `±131072`) is
///   refused with `-32602`.
/// - `duration: 0` is refused with `-32602`; `65536` is accepted (32-bit).
/// - While active, `getPilot` reports `sceneId: 248` and `effect: "pulse"`,
///   keeps `state` unchanged (an off bulb stays off), and restores the
///   pre-pulse state when the timer expires.
fn apply_pulse(state: &mut State, params: Option<&Value>) -> Result<Duration, (i64, String)> {
    let invalid = || (-32602, "Invalid params".to_owned());
    let params = params.and_then(Value::as_object).ok_or_else(invalid)?;
    let delta = params
        .get("delta")
        .and_then(Value::as_i64)
        .ok_or_else(invalid)?;
    let duration = params
        .get("duration")
        .and_then(Value::as_i64)
        .ok_or_else(invalid)?;

    if delta.rem_euclid(65_536) == 0 || duration == 0 {
        return Err(invalid());
    }

    if state.pre_pulse_pilot.is_none() {
        state.pre_pulse_pilot = Some(state.pilot.clone());
    }
    state.pulse_epoch = state.pulse_epoch.wrapping_add(1);

    state.pilot.remove("temp");
    state.pilot.remove("speed");
    for key in ["r", "g", "b", "c", "w"] {
        state.pilot.entry(key.to_owned()).or_insert(json!(0));
    }
    state
        .pilot
        .entry("dimming".to_owned())
        .or_insert(json!(100));
    state.pilot.insert("sceneId".into(), json!(248));
    state.pilot.insert("effect".into(), json!("pulse"));

    let half_cycle_ms = duration.unsigned_abs().min(30_000);
    Ok(Duration::from_millis(half_cycle_ms.saturating_mul(2)))
}

/// Scenes whose rate can be set. Measured: `getPilot` carries `speed` for these
/// and for a populated user slot, and for nothing else.
const PACED_SCENES: &[i64] = &[
    1, 2, 3, 4, 5, 7, 8, 20, 21, 22, 23, 24, 25, 26, 27, 28, 30, 31, 32, 33, 36,
];
/// Wake up, Night light and Alarm. Measured: `dimming` is accepted for these
/// and discarded, and never appears in `getPilot`.
const FIXED_SCENES: &[i64] = &[9, 14, 35];
/// The static whites, and the temperature each reports.
const SCENE_TEMPS: &[(i64, i64)] = &[
    (11, 2700),
    (12, 4200),
    (13, 6500),
    (34, 4000),
    (38, 3500),
    (39, 5000),
];

/// Rewrites the pilot into the shape a running scene really reports.
///
/// Measured: the bulb answers with the parameters the active scene *uses* and
/// no others, which is the only way to tell which scenes take a `speed` or a
/// `dimming`. It accepts the ones that do not apply and drops them, so a client
/// that trusted the acknowledgement would believe it had set them.
fn shape_scene(pilot: &mut Map<String, Value>) {
    let Some(scene) = pilot.get("sceneId").and_then(Value::as_i64) else {
        return;
    };

    // Measured: 37 is not a scene. It leaves scene mode and sets 2200 K.
    if scene == 37 {
        pilot.insert("sceneId".into(), json!(0));
        pilot.insert("temp".into(), json!(2200));
        pilot.remove("speed");
        return;
    }
    // Measured: everything past the last scene clamps onto it, the way an
    // out-of-cctRange `temp` clamps into the model's range.
    let scene = if (42..=248).contains(&scene) {
        41
    } else {
        scene
    };
    pilot.insert("sceneId".into(), json!(scene));

    if scene == 0 {
        pilot.remove("speed");
        return;
    }
    if PACED_SCENES.contains(&scene) || (256..=265).contains(&scene) {
        pilot.entry("speed").or_insert(json!(100));
    } else {
        pilot.remove("speed");
    }
    if FIXED_SCENES.contains(&scene) {
        pilot.remove("dimming");
    } else {
        pilot.entry("dimming").or_insert(json!(100));
    }
    match SCENE_TEMPS.iter().find(|(id, _)| *id == scene) {
        Some((_, kelvin)) => pilot.insert("temp".into(), json!(kelvin)),
        None => pilot.remove("temp"),
    };
}

fn reply(latency: Option<Duration>, body: Value) -> Reaction {
    Reaction {
        latency,
        reply: Some(body.to_string().into_bytes()),
        ..Reaction::default()
    }
}

/// A channel value as the firmware reads it: the low eight bits, so 300 is 44
/// and -1 is 255. Measured; see the validation loop in [`apply`].
fn byte(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0).rem_euclid(256)
}

fn error(method: &str, code: i64, message: &str) -> Value {
    json!({
        "method": method,
        "env": "pro",
        "error": {"code": code, "message": message},
    })
}

/// The bulb's answer to something that is not a request at all. Measured: the
/// reply carries no `method`, because it never got far enough to find one.
fn parse_error() -> Value {
    json!({"env": "pro", "error": {"code": -32700, "message": "Parse error"}})
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
